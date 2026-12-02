//! Whole-file lexical resolution followed by root-relative alpha normalization.
//!
//! The index is built from a successfully parsed AST. A candidate must be a clone
//! of a definition in that AST, with ranges intact. Ranges identify occurrences;
//! they never contribute to the normalized spelling.
//!
//! PEP 695/696 headers and lazy annotations follow the Python 3.14 scope
//! rules. Lazy expressions are restricted to ones that do not introduce a
//! scope, bind names, or suspend evaluation. We apply the same restriction
//! to generic class bases and keywords; non-generic headers, decorators, and
//! function value defaults use the ordinary expression visitor.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

use ruff_python_ast as ast;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_text_size::Ranged;

mod rewrite;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct ScopeError {
    pub(super) offset: usize,
    pub(super) message: String,
}

/// The numeric scope IDs follow AST traversal order, not lexical parent order.
/// In particular, a definition's defaults belong to its enclosing lexical
/// scope, but scopes created *inside* those defaults belong to its AST subtree.
type ScopeId = usize;
type Offset = usize;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Kind {
    Module,
    Function,
    Comprehension,
    Class,
    TypeParameters,
    Annotation,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Declaration {
    Global,
    Nonlocal,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Access {
    Bind,
    Augment,
    Parameter,
    Load,
    Delete,
    Declaration,
    Attribute,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Target {
    Global,
    Binding(ScopeId, usize),
    TypeParameter(ScopeId, usize),
    ClassNamespace,
    ClassCell(ScopeId, ImplicitCell),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ImplicitCell {
    Class,
    Dict,
}

impl ImplicitCell {
    fn for_name(name: &str) -> Option<Self> {
        match name {
            "__class__" => Some(Self::Class),
            "__classdict__" => Some(Self::Dict),
            _ => None,
        }
    }
}

struct Site {
    target: Target,
    mangled: Option<String>,
    dynamic_class: bool,
    super_class: Option<Target>,
    attribute: bool,
}

struct RawSite<'a> {
    scope: ScopeId,
    name: Cow<'a, str>,
    raw: &'a str,
    access: Access,
}

struct Scope<'a> {
    parent: ScopeId,
    kind: Kind,
    /// A class starts a new private-name mangling context; its headers do not.
    class_name: Option<&'a str>,
    bindings: HashMap<Cow<'a, str>, (Offset, usize)>,
    declarations: HashMap<Cow<'a, str>, Declaration>,
    enclosing_header_error: Option<Offset>,
}

#[derive(Clone, Copy)]
struct Candidate {
    root: ScopeId,
    end: ScopeId,
    enclosing_header_error: Option<Offset>,
}

pub(super) struct ScopeIndex {
    candidates: HashMap<Offset, Candidate>,
    sites: HashMap<Offset, Site>,
    errors: BTreeMap<Offset, String>,
    class_names: HashMap<ScopeId, String>,
    private_imports: HashMap<Offset, String>,
    stringized_annotations: HashSet<Offset>,
}

impl ScopeIndex {
    pub(super) fn new(body: &[ast::Stmt]) -> Self {
        let mut builder = Builder::new(body);
        builder.visit_body(body);
        builder.finish()
    }

    pub(super) fn normalize(&self, function: &mut ast::StmtFunctionDef) -> Result<(), ScopeError> {
        let offset = function.name.start().to_usize();
        let Some(&candidate) = self.candidates.get(&offset) else {
            return Err(ScopeError {
                offset,
                message: "function was not indexed".into(),
            });
        };
        let start = function.start().to_usize();
        let end = function.end().to_usize();
        // Ruff's function range may start at `def` rather than the first decorator.
        let start = function
            .decorator_list
            .first()
            .map_or(start, |d| start.min(d.start().to_usize()));
        if let Some((&offset, message)) = self.errors.range(start..end).next() {
            return Err(ScopeError {
                offset,
                message: message.clone(),
            });
        }
        if let Some(offset) = candidate.enclosing_header_error {
            return Err(ScopeError {
                offset,
                message: self.errors[&offset].clone(),
            });
        }
        rewrite::normalize(self, candidate, function);
        Ok(())
    }
}

struct Builder<'a> {
    scopes: Vec<Scope<'a>>,
    current: ScopeId,
    candidates: HashMap<Offset, Candidate>,
    sites: HashMap<Offset, RawSite<'a>>,
    errors: BTreeMap<Offset, String>,
    private_imports: HashMap<Offset, String>,
    postponed_annotations: bool,
    stringized_annotations: HashSet<Offset>,
    comp_iterable: bool,
    // Generic class headers mangle only names in their type parameter list.
    class_header_names: HashMap<ScopeId, HashMap<&'a str, Offset>>,
    // Walrus targets cannot coincide with any iteration variable in their
    // enclosing comprehensions (even if that iteration clause is later).
    walruses: Vec<(Offset, ScopeId, Cow<'a, str>)>,
}

impl<'a> Builder<'a> {
    fn new(body: &[ast::Stmt]) -> Self {
        let postponed_annotations = body.iter().any(|stmt| {
            matches!(stmt, ast::Stmt::ImportFrom(node)
                if node.level == 0
                    && node.module.as_ref().is_some_and(|module| module == "__future__")
                    && node.names.iter().any(|alias| alias.name.as_str() == "annotations"))
        });
        Self {
            scopes: vec![Scope::new(0, Kind::Module, None)],
            current: 0,
            candidates: HashMap::new(),
            sites: HashMap::new(),
            errors: BTreeMap::new(),
            private_imports: HashMap::new(),
            postponed_annotations,
            stringized_annotations: HashSet::new(),
            comp_iterable: false,
            class_header_names: HashMap::new(),
            walruses: Vec::new(),
        }
    }

    fn error(&mut self, offset: Offset, message: &str) {
        self.errors.entry(offset).or_insert_with(|| message.into());
    }

    fn child(&mut self, kind: Kind, class_name: Option<&'a str>) -> ScopeId {
        let id = self.scopes.len();
        let parent = &self.scopes[self.current];
        let mut scope = Scope::new(self.current, kind, class_name.or(parent.class_name));
        scope.enclosing_header_error = parent.enclosing_header_error;
        self.scopes.push(scope);
        id
    }

    fn site(&mut self, scope: ScopeId, raw: &'a str, offset: Offset, access: Access) {
        let block = &self.scopes[scope];
        let header = if block.kind == Kind::Annotation {
            block.parent
        } else {
            scope
        };
        let mut name = mangle(block.class_name, raw);
        if matches!(name, Cow::Owned(_))
            && let Some(names) = self.class_header_names.get(&header)
        {
            if let Some(&declaration) = names.get(raw) {
                if offset < declaration && access != Access::Attribute {
                    // The symbol pass has not enabled mangling for this name
                    // yet, but CPython's code generator knows the full list.
                    self.error(
                        offset,
                        "forward reference to a private class type parameter is unsupported",
                    );
                }
            } else {
                name = Cow::Borrowed(raw);
            }
        }
        let block = &mut self.scopes[scope];
        if matches!(
            access,
            Access::Bind | Access::Augment | Access::Parameter | Access::Delete
        ) {
            let binding = block.bindings.entry(name.clone()).or_insert((offset, 0));
            binding.0 = binding.0.min(offset);
        }
        let prev = self.sites.insert(
            offset,
            RawSite {
                scope,
                name,
                raw,
                access,
            },
        );
        debug_assert!(prev.is_none(), "duplicate name site at byte {offset}");
    }

    fn identifier(&mut self, name: &'a ast::Identifier, access: Access) {
        self.site(self.current, name.as_str(), name.start().to_usize(), access);
    }

    fn optional_binding(&mut self, name: Option<&'a ast::Identifier>) {
        if let Some(name) = name {
            self.identifier(name, Access::Bind);
        }
    }

    fn declarations(&mut self, names: &'a [ast::Identifier], declaration: Declaration) {
        for name in names {
            let offset = name.start().to_usize();
            let scope = &self.scopes[self.current];
            let key = mangle(scope.class_name, name.as_str());
            if key == "__type_params__"
                && scope.kind == Kind::Class
                && self.scopes[scope.parent].kind == Kind::TypeParameters
            {
                self.error(
                    offset,
                    "generic class binds __type_params__ before declarations",
                );
            }
            let scope = &mut self.scopes[self.current];
            if scope
                .declarations
                .insert(key, declaration)
                .is_some_and(|previous| previous != declaration)
            {
                self.error(offset, "name declared both global and nonlocal");
            }
            self.identifier(name, Access::Declaration);
        }
    }

    fn parameters(&mut self, scope: ScopeId, parameters: &'a ast::Parameters) {
        for parameter in parameters.iter() {
            let name = parameter.name();
            self.site(
                scope,
                name.as_str(),
                name.start().to_usize(),
                Access::Parameter,
            );
        }
    }

    fn type_parameter_scope(
        &mut self,
        params: Option<&'a ast::TypeParams>,
        class_name: Option<&'a str>,
    ) -> ScopeId {
        let Some(params) = params else {
            return self.current;
        };
        let scope = self.child(Kind::TypeParameters, class_name);
        if class_name.is_some() {
            self.class_header_names.insert(
                scope,
                params
                    .type_params
                    .iter()
                    .map(|param| (param.name().as_str(), param.name().start().to_usize()))
                    .collect(),
            );
        }
        scope
    }

    fn visit_type_parameter_list(&mut self, params: Option<&'a ast::TypeParams>) {
        let Some(params) = params else {
            return;
        };
        for param in &params.type_params {
            let name = param.name();
            let offset = name.start().to_usize();
            let block = &self.scopes[self.current];
            if block
                .bindings
                .contains_key(&mangle(block.class_name, name.as_str()))
            {
                self.error(offset, "duplicate type parameter");
            }
            if matches!(name.as_str(), "__classdict__" | "__debug__") {
                self.error(offset, "reserved type parameter name");
            }
            self.identifier(name, Access::Bind);
            if let ast::TypeParam::TypeVar(param) = param
                && let Some(bound) = &param.bound
            {
                self.resolved_annotation(bound);
            }
            if let Some(default) = param.default() {
                self.resolved_annotation(default);
            }
        }
    }

    fn imports(&mut self, aliases: &'a [ast::Alias], module: Option<&ast::Identifier>) {
        let class = self.scopes[self.current].class_name;
        for alias in aliases {
            let path = alias.name.as_str();
            let offset = alias.name.start().to_usize();
            if path == "*" {
                if self.current != 0 {
                    self.error(offset, "star import outside module scope");
                }
                continue;
            }
            // Relative `from . import ...` has no module, but cannot contain a
            // dotted member name, so the first-component rule also works there.
            let (name, binding_offset) = alias.asname.as_ref().map_or_else(
                || (path.split_once('.').map_or(path, |(head, _)| head), offset),
                |name| (name.as_str(), name.start().to_usize()),
            );
            self.site(self.current, name, binding_offset, Access::Bind);
            // Keep the import path verbatim. If CPython mangles the *path*, put
            // that context on the encoded alias instead of changing the path.
            if let Some(class) = class
                && (matches!(mangle(Some(class), path), Cow::Owned(_))
                    || module
                        .is_some_and(|m| matches!(mangle(Some(class), m.as_str()), Cow::Owned(_))))
            {
                self.private_imports
                    .insert(offset, class.trim_start_matches('_').into());
            }
        }
    }

    fn comprehension(
        &mut self,
        generators: &'a [ast::Comprehension],
        expressions: impl IntoIterator<Item = &'a ast::Expr>,
    ) {
        let Some((first, rest)) = generators.split_first() else {
            return;
        };
        let outer = self.current;
        let scope = self.child(Kind::Comprehension, None);
        self.comprehension_iterable(&first.iter);
        self.current = scope;
        self.visit_expr(&first.target);
        for test in &first.ifs {
            self.visit_expr(test);
        }
        for generator in rest {
            self.comprehension_iterable(&generator.iter);
            self.visit_expr(&generator.target);
            for test in &generator.ifs {
                self.visit_expr(test);
            }
        }
        for expr in expressions {
            self.visit_expr(expr);
        }
        self.current = outer;
    }

    fn comprehension_iterable(&mut self, expression: &'a ast::Expr) {
        let old = std::mem::replace(&mut self.comp_iterable, true);
        self.visit_expr(expression);
        self.comp_iterable = old;
    }

    fn named_expr(&mut self, expr: &'a ast::ExprNamed) {
        let offset = expr.start().to_usize();
        if self.comp_iterable {
            self.error(offset, "assignment expression in comprehension iterable");
        }
        let ast::Expr::Name(target) = expr.target.as_ref() else {
            self.error(offset, "unsupported assignment expression target");
            return;
        };
        let mut scope = self.current;
        while self.scopes[scope].kind == Kind::Comprehension {
            scope = self.scopes[scope].parent;
        }
        let offset = target.start().to_usize();
        if scope != self.current {
            if self.scopes[scope].kind == Kind::Class {
                self.error(offset, "assignment expression in a class comprehension");
            }
            let name = mangle(self.scopes[scope].class_name, target.id.as_str());
            self.walruses.push((offset, self.current, name));
        }
        self.site(scope, target.id.as_str(), offset, Access::Bind);
        self.visit_expr(&expr.value);
    }
}

impl<'a> Scope<'a> {
    fn new(parent: ScopeId, kind: Kind, class_name: Option<&'a str>) -> Self {
        Self {
            parent,
            kind,
            class_name,
            bindings: HashMap::new(),
            declarations: HashMap::new(),
            enclosing_header_error: None,
        }
    }
}

fn mangle<'a>(class: Option<&str>, name: &'a str) -> Cow<'a, str> {
    if let Some(class) = class.map(|name| name.trim_start_matches('_'))
        && !class.is_empty()
        && name.starts_with("__")
        && !name.ends_with("__")
        && !name.contains('.')
    {
        return Cow::Owned(format!("_{class}{name}"));
    }
    Cow::Borrowed(name)
}

impl<'a> Visitor<'a> for Builder<'a> {
    fn visit_stmt(&mut self, stmt: &'a ast::Stmt) {
        match stmt {
            ast::Stmt::FunctionDef(node) => {
                self.identifier(&node.name, Access::Bind);
                let outer = self.current;
                let root = self.scopes.len();
                let type_params = node.type_params.as_deref();
                let header = self.type_parameter_scope(type_params, None);
                self.current = header;
                let scope = self.child(Kind::Function, None);
                self.current = outer;
                // Decorators and value defaults run outside the type-parameter
                // scope, unlike signature annotations and the function body.
                for decorator in &node.decorator_list {
                    self.visit_decorator(decorator);
                }
                self.parameters(scope, &node.parameters);
                for default in node.parameters.iter().filter_map(|p| p.default()) {
                    self.visit_expr(default);
                }
                self.current = header;
                self.visit_type_parameter_list(type_params);
                for annotation in node.parameters.iter().filter_map(|p| p.annotation()) {
                    self.visit_annotation(annotation);
                }
                if let Some(returns) = node.returns.as_deref() {
                    self.visit_annotation(returns);
                }
                self.current = scope;
                self.visit_body(&node.body);
                self.current = outer;
                self.candidates.insert(
                    node.name.start().to_usize(),
                    Candidate {
                        root,
                        end: self.scopes.len(),
                        enclosing_header_error: self.scopes[scope].enclosing_header_error,
                    },
                );
            }
            ast::Stmt::ClassDef(node) => {
                self.identifier(&node.name, Access::Bind);
                let outer = self.current;
                for decorator in &node.decorator_list {
                    self.visit_decorator(decorator);
                }
                let type_params = node.type_params.as_deref();
                let class_name = Some(node.name.as_str());
                self.current = self.type_parameter_scope(type_params, class_name);
                self.visit_type_parameter_list(type_params);
                if let Some(arguments) = node.arguments.as_deref() {
                    self.visit_arguments(arguments);
                }
                self.current = self.child(Kind::Class, class_name);
                if let Some(params) = type_params {
                    // Classes are not candidates by themselves. Surface an
                    // unsupported generic header when scanning its methods.
                    let start = params.start().to_usize();
                    let end = node
                        .arguments
                        .as_deref()
                        .map_or(params.end(), |args| args.end())
                        .to_usize();
                    if let Some((&offset, _)) = self.errors.range(start..end).next() {
                        self.scopes[self.current].enclosing_header_error = Some(offset);
                    }
                    self.scopes[self.current].bindings.insert(
                        Cow::Borrowed("__type_params__"),
                        (node.name.start().to_usize(), 0),
                    );
                }
                self.visit_body(&node.body);
                self.current = outer;
            }
            ast::Stmt::Global(node) => self.declarations(&node.names, Declaration::Global),
            ast::Stmt::Nonlocal(node) => self.declarations(&node.names, Declaration::Nonlocal),
            ast::Stmt::Import(node) => self.imports(&node.names, None),
            ast::Stmt::ImportFrom(node) => self.imports(&node.names, node.module.as_ref()),
            ast::Stmt::TypeAlias(node) => {
                self.visit_expr(&node.name);
                let outer = self.current;
                let type_params = node.type_params.as_deref();
                self.current = self.type_parameter_scope(type_params, None);
                self.visit_type_parameter_list(type_params);
                // Alias values are lazy even with the future import.
                self.resolved_annotation(&node.value);
                self.current = outer;
            }
            ast::Stmt::AugAssign(node) => {
                if let ast::Expr::Name(target) = node.target.as_ref() {
                    self.site(
                        self.current,
                        target.id.as_str(),
                        target.start().to_usize(),
                        Access::Augment,
                    );
                } else {
                    self.visit_expr(&node.target);
                }
                self.visit_expr(&node.value);
            }
            ast::Stmt::AnnAssign(node) => {
                // A parenthesized bare name without a value is neither read
                // nor bound. Complex targets can still evaluate subexpressions.
                if node.simple || node.value.is_some() || !node.target.is_name_expr() {
                    self.visit_expr(&node.target);
                }
                // Function-local annotated assignments do not evaluate the
                // annotation. Retain its exact structural names, without
                // treating names in it as runtime references or binders.
                if self.scopes[self.current].kind == Kind::Function || !node.simple {
                    self.inert_annotation(&node.annotation);
                } else {
                    self.visit_annotation(&node.annotation);
                }
                if let Some(value) = node.value.as_deref() {
                    self.visit_expr(value);
                }
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a ast::Expr) {
        let kind = self.scopes[self.current].kind;
        if matches!(kind, Kind::Annotation | Kind::TypeParameters) && annotation_has_scope(expr) {
            self.error(
                expr.start().to_usize(),
                if kind == Kind::TypeParameters {
                    "scope-changing expression in generic class header is unsupported"
                } else {
                    "scope-changing expression in annotation is unsupported"
                },
            );
            return;
        }
        match expr {
            ast::Expr::Name(node) => {
                let access = match node.ctx {
                    ast::ExprContext::Load | ast::ExprContext::Invalid => Access::Load,
                    ast::ExprContext::Store => Access::Bind,
                    ast::ExprContext::Del => Access::Delete,
                };
                self.site(
                    self.current,
                    node.id.as_str(),
                    node.start().to_usize(),
                    access,
                );
            }
            ast::Expr::Attribute(node) => {
                self.identifier(&node.attr, Access::Attribute);
                visitor::walk_expr(self, expr);
            }
            ast::Expr::Named(node) => self.named_expr(node),
            ast::Expr::Lambda(node) => {
                let outer = self.current;
                let scope = self.child(Kind::Function, None);
                if let Some(parameters) = node.parameters.as_deref() {
                    self.parameters(scope, parameters);
                    for default in parameters.iter().filter_map(|p| p.default()) {
                        self.visit_expr(default);
                    }
                }
                self.current = scope;
                self.visit_expr(&node.body);
                self.current = outer;
            }
            ast::Expr::ListComp(node) => self.comprehension(&node.generators, [node.elt.as_ref()]),
            ast::Expr::SetComp(node) => self.comprehension(&node.generators, [node.elt.as_ref()]),
            ast::Expr::DictComp(node) => self.comprehension(
                &node.generators,
                node.key.as_deref().into_iter().chain([node.value.as_ref()]),
            ),
            ast::Expr::Generator(node) => self.comprehension(&node.generators, [node.elt.as_ref()]),
            _ => visitor::walk_expr(self, expr),
        }
    }

    fn visit_annotation(&mut self, expr: &'a ast::Expr) {
        if self.postponed_annotations {
            // CPython stores the expression as text, without resolving or
            // mangling any of its identifiers or binding names in this block.
            self.stringized_annotations.insert(expr.start().to_usize());
            self.inert_annotation(expr);
        } else {
            self.resolved_annotation(expr);
        }
    }

    fn visit_except_handler(&mut self, handler: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(node) = handler;
        self.optional_binding(node.name.as_ref());
        visitor::walk_except_handler(self, handler);
    }

    fn visit_pattern(&mut self, pattern: &'a ast::Pattern) {
        self.optional_binding(match pattern {
            ast::Pattern::MatchAs(node) => node.name.as_ref(),
            ast::Pattern::MatchStar(node) => node.name.as_ref(),
            ast::Pattern::MatchMapping(node) => node.rest.as_ref(),
            _ => None,
        });
        visitor::walk_pattern(self, pattern);
    }
}

fn annotation_has_scope(expr: &ast::Expr) -> bool {
    matches!(
        expr,
        ast::Expr::Named(_)
            | ast::Expr::Lambda(_)
            | ast::Expr::ListComp(_)
            | ast::Expr::SetComp(_)
            | ast::Expr::DictComp(_)
            | ast::Expr::Generator(_)
            | ast::Expr::Yield(_)
            | ast::Expr::YieldFrom(_)
            | ast::Expr::Await(_)
    )
}

impl<'a> Builder<'a> {
    fn resolved_annotation(&mut self, expr: &'a ast::Expr) {
        let outer = self.current;
        self.current = self.child(Kind::Annotation, None);
        self.visit_expr(expr);
        self.current = outer;
    }

    fn inert_annotation(&mut self, expr: &'a ast::Expr) {
        struct Validate(Option<Offset>);
        impl<'a> Visitor<'a> for Validate {
            fn visit_expr(&mut self, expr: &'a ast::Expr) {
                if annotation_has_scope(expr) {
                    self.0.get_or_insert(expr.start().to_usize());
                } else {
                    visitor::walk_expr(self, expr);
                }
            }
        }
        let mut validator = Validate(None);
        validator.visit_expr(expr);
        if let Some(offset) = validator.0 {
            self.error(
                offset,
                "scope-changing expression in annotation is unsupported",
            );
        }
    }

    fn finish(mut self) -> ScopeIndex {
        for (offset, mut scope, name) in std::mem::take(&mut self.walruses) {
            while self.scopes[scope].kind == Kind::Comprehension {
                if self.scopes[scope].bindings.contains_key(&name) {
                    self.error(
                        offset,
                        "assignment expression rebinds a comprehension iteration variable",
                    );
                    break;
                }
                scope = self.scopes[scope].parent;
            }
        }
        for scope in &mut self.scopes {
            // Whole-block declarations apply to earlier reads and all binders.
            scope
                .bindings
                .retain(|name, _| !scope.declarations.contains_key(name));
            let mut bindings: Vec<_> = scope.bindings.values_mut().collect();
            bindings.sort_unstable_by_key(|binding| binding.0);
            for (id, binding) in bindings.into_iter().enumerate() {
                binding.1 = id;
            }
        }
        let mut sites = HashMap::with_capacity(self.sites.len());
        for (offset, site) in std::mem::take(&mut self.sites) {
            let scope = &self.scopes[site.scope];
            let target = if site.access == Access::Attribute {
                Target::Global // not a lexical lookup
            } else if site.access == Access::Parameter
                && scope.declarations.contains_key(&site.name)
            {
                self.error(offset, "parameter declared global or nonlocal");
                Target::Global
            } else if let Some(target) = self.resolve(site.scope, &site.name) {
                if let Target::TypeParameter(owner, _) = target
                    && site.access == Access::Declaration
                    && scope.declarations.get(&site.name) == Some(&Declaration::Nonlocal)
                    && !self.class_masks_type_parameter(scope.parent, owner, &site.name)
                {
                    self.error(offset, "nonlocal binding not allowed for a type parameter");
                }
                target
            } else {
                self.error(offset, "nonlocal name has no enclosing binding");
                Target::Global
            };
            let scope = &self.scopes[site.scope];
            let dynamic_class = if scope.kind == Kind::Class {
                // Augmented assignment reads the namespace before storing,
                // including when the store is to a nonlocal cell.
                matches!(site.access, Access::Load | Access::Augment)
                    && scope.declarations.get(&site.name) != Some(&Declaration::Global)
            } else {
                site.access == Access::Load && self.visible_class(site.scope).is_some_and(|class| {
                    self.scopes[class].declarations.get(&site.name) != Some(&Declaration::Global)
                        && !matches!(target, Target::TypeParameter(owner, _) if owner == site.scope)
                })
            };
            let super_class = (site.access == Access::Load
                && site.name == "super"
                && !matches!(scope.kind, Kind::Class | Kind::Module))
            .then(|| self.resolve(site.scope, "__class__"))
            .flatten()
            .filter(|target| *target != Target::Global && *target != Target::ClassNamespace);
            sites.insert(
                offset,
                Site {
                    target,
                    mangled: (site.name != site.raw).then(|| site.name.into_owned()),
                    dynamic_class,
                    super_class,
                    attribute: site.access == Access::Attribute,
                },
            );
        }
        let class_names = self
            .scopes
            .iter()
            .enumerate()
            .filter(|(_, scope)| scope.kind == Kind::Class)
            .map(|(id, scope)| (id, scope.class_name.unwrap_or_default().into()))
            .collect();
        ScopeIndex {
            candidates: self.candidates,
            sites,
            errors: self.errors,
            class_names,
            private_imports: self.private_imports,
            stringized_annotations: self.stringized_annotations,
        }
    }

    /// Only annotation blocks and the immediate generic header may look
    /// through a containing class namespace. A function/class body does not
    /// inherit this lookup mode from its generic header.
    fn visible_class(&self, id: ScopeId) -> Option<ScopeId> {
        let scope = &self.scopes[id];
        let mut parent = scope.parent;
        match scope.kind {
            Kind::Annotation if self.scopes[parent].kind == Kind::TypeParameters => {
                parent = self.scopes[parent].parent;
            }
            Kind::Annotation | Kind::TypeParameters => {}
            _ => return None,
        }
        (self.scopes[parent].kind == Kind::Class).then_some(parent)
    }

    fn resolve(&self, id: ScopeId, name: &str) -> Option<Target> {
        let scope = &self.scopes[id];
        match scope.declarations.get(name) {
            Some(Declaration::Global) => return Some(Target::Global),
            Some(Declaration::Nonlocal) => return self.enclosing(scope.parent, name, true),
            None => {}
        }
        if scope.kind == Kind::Module {
            return Some(Target::Global);
        }
        if let Some(&(_, binding)) = scope.bindings.get(name) {
            return Some(match scope.kind {
                Kind::Class => Target::ClassNamespace,
                Kind::TypeParameters => Target::TypeParameter(id, binding),
                _ => Target::Binding(id, binding),
            });
        }
        // In class-visible annotation scopes a class-local spelling suppresses
        // closure fallback (even to a type parameter). Otherwise lookup can
        // still try the class dictionary before the lexical fallback at runtime.
        if let Some(class) = self.visible_class(id) {
            let class = &self.scopes[class];
            if class.declarations.get(name) == Some(&Declaration::Global) {
                return Some(Target::Global);
            }
            if class.bindings.contains_key(name) {
                return Some(Target::ClassNamespace);
            }
        }
        self.enclosing(scope.parent, name, false)
    }

    /// CPython clears the type-parameter flag when analyzing a class-local
    /// binding, but still passes the outer binding to its children. That
    /// permits `nonlocal` in a method to reach the original type parameter.
    fn class_masks_type_parameter(&self, mut id: ScopeId, owner: ScopeId, name: &str) -> bool {
        while id != owner {
            let scope = &self.scopes[id];
            if scope.kind == Kind::Class && scope.bindings.contains_key(name) {
                return true;
            }
            id = scope.parent;
        }
        false
    }

    fn enclosing(&self, mut id: ScopeId, name: &str, require_nonlocal: bool) -> Option<Target> {
        while id != 0 {
            let scope = &self.scopes[id];
            if scope.kind == Kind::Class {
                // Class namespace entries are not closure bindings, but the
                // compiler's implicit class and class-dictionary cells are.
                if let Some(cell) = ImplicitCell::for_name(name) {
                    return Some(Target::ClassCell(id, cell));
                }
            } else {
                if let Some(&(_, binding)) = scope.bindings.get(name) {
                    return Some(if scope.kind == Kind::TypeParameters {
                        Target::TypeParameter(id, binding)
                    } else {
                        Target::Binding(id, binding)
                    });
                }
                if scope.declarations.get(name) == Some(&Declaration::Global) {
                    return (!require_nonlocal).then_some(Target::Global);
                }
            }
            id = scope.parent;
        }
        (!require_nonlocal).then_some(Target::Global)
    }
}
