//! Compare the members and call shapes visible in scanned class definitions.

use std::collections::{BTreeMap, HashSet};

use ruff_python_ast::{self as ast, Expr, Stmt};

use super::{Class, ClassId, Index, ScopeId, Symbol, bases, evidence::Usage, forward_reference};

type Type = Option<String>;

pub(super) type Members<'a> = BTreeMap<&'a str, Member<'a>>;

pub(super) enum Member<'a> {
    Method(Vec<Method<'a>>),
    Data {
        ty: MemberType<'a>,
        writable: bool,
        class_var: bool,
        abstract_member: bool,
    },
}

pub(super) enum MemberType<'a> {
    Declared(ScopeId, Option<&'a Expr>),
    Literal(Type),
}

impl MemberType<'_> {
    fn resolve(&self, index: &Index<'_>, arguments: Option<&TypeArguments>) -> Type {
        match self {
            Self::Declared(scope, expr) => {
                expr.and_then(|expr| annotation_with(index, *scope, expr, arguments))
            }
            Self::Literal(ty) => ty.clone(),
        }
    }
}

pub(super) struct Method<'a> {
    node: &'a ast::StmtFunctionDef,
    kind: MethodKind,
    scope: ScopeId,
    abstract_member: bool,
    overload: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MethodKind {
    Instance,
    Class,
    Static,
}

fn builtin(name: &str) -> bool {
    matches!(
        name,
        "bool"
            | "bytes"
            | "complex"
            | "dict"
            | "float"
            | "frozenset"
            | "int"
            | "list"
            | "object"
            | "set"
            | "str"
            | "tuple"
    )
}

pub(super) struct TypeArguments {
    scope: ScopeId,
    substitutions: BTreeMap<String, Type>,
}

pub(super) fn type_arguments(
    index: &Index<'_>,
    protocol: ClassId,
    usage: &Usage<'_>,
) -> TypeArguments {
    let class = &index.classes[protocol];
    let mut result = TypeArguments {
        scope: class.body_scope,
        substitutions: BTreeMap::new(),
    };
    let quoted = if let Expr::StringLiteral(literal) = usage.annotation {
        forward_reference(literal)
    } else {
        None
    };
    let Expr::Subscript(annotation) = quoted.as_ref().unwrap_or(usage.annotation) else {
        return result;
    };
    let args = elements(&annotation.slice);
    let params: Vec<_> = if let Some(params) = &class.node.type_params {
        params
            .iter()
            .filter_map(|param| match param {
                ast::TypeParam::TypeVar(var) => Some(var.name.as_str()),
                _ => None,
            })
            .collect()
    } else {
        bases(class.node).find_map(|base| {
            let Expr::Subscript(subscript) = base else { return None };
            if !matches!(index.resolve(class.scope, base), Some(Symbol::External(path)) if path == "typing.Protocol" || path == "typing.Generic") {
                return None;
            }
            elements(&subscript.slice).iter().map(|arg| match arg {
                Expr::Name(name) => Some(name.id.as_str()),
                _ => None,
            }).collect::<Option<Vec<_>>>()
        }).unwrap_or_default()
    };
    if args.len() == params.len() {
        result
            .substitutions
            .extend(params.into_iter().zip(args).map(|(name, arg)| {
                (
                    name.to_owned(),
                    self::annotation(index, usage.annotation_scope, arg),
                )
            }));
    }
    result
}

fn elements(expr: &Expr) -> &[Expr] {
    if let Expr::Tuple(tuple) = expr {
        &tuple.elts
    } else {
        std::slice::from_ref(expr)
    }
}

fn annotation(index: &Index<'_>, scope: ScopeId, expr: &Expr) -> Type {
    annotation_with(index, scope, expr, None)
}

fn annotation_with(
    index: &Index<'_>,
    scope: ScopeId,
    expr: &Expr,
    arguments: Option<&TypeArguments>,
) -> Type {
    if let Some(arguments) = arguments
        && arguments.scope == scope
        && let Expr::Name(name) = expr
        && let Some(ty) = arguments.substitutions.get(name.id.as_str())
    {
        return ty.clone();
    }
    match expr {
        Expr::StringLiteral(literal) => {
            annotation_with(index, scope, &forward_reference(literal)?, arguments)
        }
        Expr::NoneLiteral(_) => Some("None".to_owned()),
        Expr::Subscript(node) => {
            let outer = annotation_with(index, scope, &node.value, arguments)?;
            let args = elements(&node.slice)
                .iter()
                .map(|elt| annotation_with(index, scope, elt, arguments))
                .collect::<Option<Vec<_>>>()?
                .join(",");
            Some(format!("{outer}[{args}]"))
        }
        Expr::BinOp(node) if node.op == ast::Operator::BitOr => {
            let mut types = [
                annotation_with(index, scope, &node.left, arguments)?,
                annotation_with(index, scope, &node.right, arguments)?,
            ];
            types.sort_unstable();
            Some(types.join("|"))
        }
        _ => match index.resolve(scope, expr) {
            Some(Symbol::Class(class)) => Some(index.protocol_name(class)),
            Some(Symbol::External(path)) if path != "typing.Any" => {
                let name = path
                    .strip_prefix("typing.")
                    .or_else(|| path.strip_prefix("builtins."));
                if let Some(name) = name
                    && builtin(&name.to_ascii_lowercase())
                {
                    return Some(name.to_ascii_lowercase());
                }
                Some(path)
            }
            None => {
                let name = super::expression_path(expr)?;
                (builtin(&name) || name == "None").then_some(name)
            }
            _ => None,
        },
    }
}

fn class_var(index: &Index<'_>, scope: ScopeId, expr: &Expr) -> bool {
    matches!(index.resolve(scope, expr), Some(Symbol::External(path)) if path == "typing.ClassVar")
}

fn compatible(from: Type, to: Type, invariant: bool) -> bool {
    match (from, to) {
        (Some(from), Some(to)) => {
            from == to
                || (!invariant
                    && (to == "object"
                        || matches!(
                            (from.as_str(), to.as_str()),
                            ("bool", "int") | ("int", "float" | "complex") | ("float", "complex")
                        )))
        }
        _ => true,
    }
}

fn literal_type(expr: &Expr) -> Type {
    let literal = match expr {
        Expr::StringLiteral(_) => "str",
        Expr::BytesLiteral(_) => "bytes",
        Expr::BooleanLiteral(_) => "bool",
        Expr::NoneLiteral(_) => "None",
        Expr::NumberLiteral(number) => match number.value {
            ast::Number::Int(_) => "int",
            ast::Number::Float(_) => "float",
            ast::Number::Complex { .. } => "complex",
        },
        _ => return None,
    };
    Some(literal.to_owned())
}

pub(super) fn collect<'a>(index: &Index<'a>, class: &Class<'a>) -> Members<'a> {
    let mut members = BTreeMap::new();
    let mut instance_members = BTreeMap::new();
    let scope = class.body_scope;
    for stmt in &class.node.body {
        match stmt {
            Stmt::FunctionDef(node) => {
                let name = node.name.as_str();
                let mut kind = MethodKind::Instance;
                let mut property = false;
                let mut setter = false;
                let mut abstract_member = false;
                let mut overload = false;
                for decorator in &node.decorator_list {
                    match index.resolve(scope, &decorator.expression) {
                        Some(Symbol::External(path)) => match path.as_str() {
                            "abc.abstractmethod" => abstract_member = true,
                            "builtins.property" => property = true,
                            "builtins.staticmethod" => kind = MethodKind::Static,
                            "builtins.classmethod" => kind = MethodKind::Class,
                            "typing.overload" => overload = true,
                            _ => {}
                        },
                        None => match super::expression_path(&decorator.expression).as_deref() {
                            Some("property") => property = true,
                            Some("classmethod") => kind = MethodKind::Class,
                            Some("staticmethod") => kind = MethodKind::Static,
                            Some(path) => setter |= path.strip_suffix(".setter") == Some(name),
                            None => {}
                        },
                        _ => {}
                    }
                }
                if setter {
                    if let Some(Member::Data {
                        writable,
                        abstract_member: previous,
                        ..
                    }) = members.get_mut(name)
                    {
                        *writable = true;
                        *previous |= abstract_member;
                    }
                    continue;
                }
                if property {
                    members.insert(
                        name,
                        Member::Data {
                            ty: MemberType::Declared(scope, node.returns.as_deref()),
                            writable: false,
                            class_var: false,
                            abstract_member,
                        },
                    );
                } else {
                    let method = Method {
                        node,
                        kind,
                        scope,
                        abstract_member,
                        overload,
                    };
                    match members.get_mut(name) {
                        Some(Member::Method(methods))
                            if methods.iter().all(|method| method.overload) =>
                        {
                            if overload {
                                methods.push(method);
                            }
                        }
                        _ => {
                            members.insert(name, Member::Method(vec![method]));
                        }
                    }
                }
                if name == "__init__" {
                    collect_instance(scope, node, &mut instance_members);
                }
            }
            Stmt::AnnAssign(node) => {
                if let Expr::Name(name) = &*node.target {
                    let is_class_var = class_var(index, scope, &node.annotation);
                    let declared = match (&*node.annotation, is_class_var) {
                        (Expr::Subscript(subscript), true) => &*subscript.slice,
                        _ => &*node.annotation,
                    };
                    let ty = MemberType::Declared(scope, Some(declared));
                    members.insert(
                        name.id.as_str(),
                        Member::Data {
                            ty,
                            writable: true,
                            class_var: is_class_var,
                            abstract_member: false,
                        },
                    );
                }
            }
            Stmt::Assign(node) => {
                for target in &node.targets {
                    if let Expr::Name(name) = target {
                        members.insert(
                            name.id.as_str(),
                            Member::Data {
                                ty: MemberType::Literal(literal_type(&node.value)),
                                writable: true,
                                class_var: false,
                                abstract_member: false,
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }
    for (name, data) in instance_members {
        members.entry(name).or_insert(data);
    }
    members
}

fn collect_instance<'a>(scope: ScopeId, node: &'a ast::StmtFunctionDef, members: &mut Members<'a>) {
    let Some(receiver) = node
        .parameters
        .posonlyargs
        .first()
        .or_else(|| node.parameters.args.first())
    else {
        return;
    };
    for stmt in &node.body {
        let (target, ty) = match stmt {
            Stmt::AnnAssign(assign) => (
                &*assign.target,
                MemberType::Declared(scope, Some(&assign.annotation)),
            ),
            Stmt::Assign(assign) if assign.targets.len() == 1 => {
                let ty = match &*assign.value {
                    Expr::Name(name) => MemberType::Declared(
                        scope,
                        node.parameters
                            .find(name.id.as_str())
                            .and_then(|param| param.parameter.annotation.as_deref()),
                    ),
                    value => MemberType::Literal(literal_type(value)),
                };
                (&assign.targets[0], ty)
            }
            _ => continue,
        };
        if let Expr::Attribute(attr) = target
            && matches!(&*attr.value, Expr::Name(name) if name.id.as_str() == receiver.parameter.name.as_str())
        {
            members.insert(
                attr.attr.as_str(),
                Member::Data {
                    ty,
                    writable: true,
                    class_var: false,
                    abstract_member: false,
                },
            );
        }
    }
}

fn abstract_member(member: &Member<'_>) -> bool {
    match member {
        Member::Method(methods) => methods.iter().any(|method| method.abstract_member),
        Member::Data {
            abstract_member, ..
        } => *abstract_member,
    }
}

fn effective<'a, 'm>(
    order: &'a [ClassId],
    members: &'a [Members<'m>],
) -> impl Iterator<Item = (&'m str, &'a Member<'m>)> + use<'a, 'm> {
    let mut seen = HashSet::new();
    order
        .iter()
        .flat_map(|&id| &members[id])
        .filter_map(move |(&name, member)| seen.insert(name).then_some((name, member)))
}

pub(super) fn implements(
    index: &Index<'_>,
    actual: &[ClassId],
    required: &[ClassId],
    members: &[Members<'_>],
    arguments: Option<&TypeArguments>,
) -> bool {
    if effective(actual, members).any(|(_, member)| abstract_member(member)) {
        return false;
    }
    let mut count = 0;
    for (name, expected) in effective(required, members) {
        if matches!(
            name,
            "__init__" | "__new__" | "__slots__" | "__dict__" | "__weakref__"
        ) {
            continue;
        }
        count += 1;
        let found = actual.iter().find_map(|&class| members[class].get(name));
        let matches = match (found, expected) {
            (Some(Member::Method(found)), Member::Method(expected)) => {
                expected.iter().all(|expected| {
                    found
                        .iter()
                        .any(|found| method_matches(index, found, expected, arguments))
                })
            }
            (
                Some(Member::Data {
                    ty,
                    writable,
                    class_var,
                    ..
                }),
                Member::Data {
                    ty: expected,
                    writable: needs_write,
                    class_var: needs_class_var,
                    ..
                },
            ) => {
                class_var == needs_class_var
                    && (!needs_write || *writable)
                    && compatible(
                        ty.resolve(index, None),
                        expected.resolve(index, arguments),
                        *needs_write,
                    )
            }
            _ => false,
        };
        if !matches {
            return false;
        }
    }
    arguments.is_some() || count > 0
}

type Parameter<'a> = &'a ast::ParameterWithDefault;

fn method_matches(
    index: &Index<'_>,
    found: &Method<'_>,
    expected: &Method<'_>,
    arguments: Option<&TypeArguments>,
) -> bool {
    if found.node.is_async != expected.node.is_async || found.kind != expected.kind {
        return false;
    }
    let actual = &found.node.parameters;
    let required = &expected.node.parameters;
    let skip = usize::from(expected.kind != MethodKind::Static);
    let positional = |method: &ast::Parameters| method.posonlyargs.len() + method.args.len();
    if positional(actual) < skip || positional(required) < skip {
        return false;
    }

    let actual_pos: Vec<_> = actual
        .posonlyargs
        .iter()
        .chain(&actual.args)
        .skip(skip)
        .collect();
    let required_pos: Vec<_> = required
        .posonlyargs
        .iter()
        .chain(&required.args)
        .skip(skip)
        .collect();
    let actual_posonly = actual.posonlyargs.len().saturating_sub(skip);
    let required_posonly = required.posonlyargs.len().saturating_sub(skip);
    let type_accepts = |from: &ast::Parameter, to: &ast::Parameter| {
        compatible(
            from.annotation
                .as_deref()
                .and_then(|expr| annotation_with(index, expected.scope, expr, arguments)),
            to.annotation
                .as_deref()
                .and_then(|expr| annotation(index, found.scope, expr)),
            false,
        )
    };
    let accepts = |to: Parameter<'_>, from: Parameter<'_>| {
        (from.default.is_none() || to.default.is_some())
            && type_accepts(&from.parameter, &to.parameter)
    };
    for (position, &parameter) in required_pos.iter().enumerate() {
        let by_name = position >= required_posonly;
        if let Some(&target) = actual_pos.get(position) {
            if (by_name
                && (position < actual_posonly
                    || parameter.parameter.name.as_str() != target.parameter.name.as_str()))
                || !accepts(target, parameter)
            {
                return false;
            }
        } else if by_name
            || !actual
                .vararg
                .as_deref()
                .is_some_and(|target| type_accepts(&parameter.parameter, target))
        {
            return false;
        }
    }
    if actual_pos
        .iter()
        .skip(required_pos.len())
        .any(|param| param.default.is_none())
    {
        return false;
    }
    for parameter in &required.kwonlyargs {
        let target = actual
            .kwonlyargs
            .iter()
            .find(|target| target.parameter.name.as_str() == parameter.parameter.name.as_str());
        if !target.map_or_else(
            || {
                actual
                    .kwarg
                    .as_deref()
                    .is_some_and(|target| type_accepts(&parameter.parameter, target))
            },
            |target| accepts(target, parameter),
        ) {
            return false;
        }
    }
    if actual.kwonlyargs.iter().any(|target| {
        target.default.is_none()
            && !required.kwonlyargs.iter().any(|parameter| {
                parameter.parameter.name.as_str() == target.parameter.name.as_str()
            })
    }) {
        return false;
    }
    if required.vararg.as_deref().is_some_and(|parameter| {
        !actual
            .vararg
            .as_deref()
            .is_some_and(|target| type_accepts(parameter, target))
    }) || required.kwarg.as_deref().is_some_and(|parameter| {
        !actual
            .kwarg
            .as_deref()
            .is_some_and(|target| type_accepts(parameter, target))
    }) {
        return false;
    }

    compatible(
        found
            .node
            .returns
            .as_deref()
            .and_then(|expr| annotation(index, found.scope, expr)),
        expected
            .node
            .returns
            .as_deref()
            .and_then(|expr| annotation_with(index, expected.scope, expr, arguments)),
        false,
    )
}
