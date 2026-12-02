use super::{Candidate, ImplicitCell, Offset, ScopeIndex, Target, ast};
use ruff_python_ast::visitor::transformer::{self, Transformer};
use ruff_text_size::Ranged;

pub(super) fn normalize(
    index: &ScopeIndex,
    candidate: Candidate,
    function: &mut ast::StmtFunctionDef,
) {
    let rewrite = Rewrite { index, candidate };
    function.name.id = "\0root".into();
    for decorator in &mut function.decorator_list {
        rewrite.visit_decorator(decorator);
    }
    if let Some(params) = &mut function.type_params {
        rewrite.visit_type_params(params);
    }
    rewrite.visit_parameters(&mut function.parameters);
    if let Some(annotation) = &mut function.returns {
        rewrite.visit_annotation(annotation);
    }
    rewrite.visit_body(&mut function.body);
}

struct Rewrite<'a> {
    index: &'a ScopeIndex,
    candidate: Candidate,
}

impl Rewrite<'_> {
    fn relative_scope(&self, scope: usize) -> Option<usize> {
        if (self.candidate.root..self.candidate.end).contains(&scope) {
            Some(scope - self.candidate.root)
        } else {
            None
        }
    }

    fn target(&self, target: Target, name: &str) -> String {
        match target {
            Target::Global => format!("\0global:{name}"),
            Target::Binding(scope, binding) => self.relative_scope(scope).map_or_else(
                || format!("\0captured:{name}"),
                |scope| format!("\0local:{scope}:{binding}"),
            ),
            Target::TypeParameter(scope, binding) => self.relative_scope(scope).map_or_else(
                || format!("\0captured-type-parameter:{name}"),
                |scope| format!("\0type-parameter:{scope}:{binding}"),
            ),
            Target::ClassNamespace => name.into(),
            Target::ClassCell(scope, cell) => {
                let kind = match cell {
                    ImplicitCell::Class => "class-cell",
                    ImplicitCell::Dict => "class-dict-cell",
                };
                self.relative_scope(scope).map_or_else(
                    || format!("\0external-{kind}:{}", self.index.class_names[&scope]),
                    |scope| format!("\0{kind}:{scope}"),
                )
            }
        }
    }

    fn spelling(&self, offset: Offset, raw: &str) -> Option<String> {
        let site = self.index.sites.get(&offset)?;
        let fixed_name = site
            .mangled
            .as_ref()
            .map(|name| format!("\0private:{raw}:{name}"));
        if site.attribute {
            return fixed_name;
        }
        let name = fixed_name.as_deref().unwrap_or(raw);
        let result = if site.dynamic_class {
            // A class lookup can see names inserted into the namespace by a
            // metaclass, even when the fallback binding is an outer local.
            let category = match site.target {
                Target::ClassNamespace => "namespace",
                Target::Global => "global-fallback",
                Target::Binding(..) => "binding-fallback",
                Target::TypeParameter(..) => "type-parameter-fallback",
                Target::ClassCell(..) => "class-cell-fallback",
            };
            format!(
                "\0class-{category}:{name}:{}",
                self.target(site.target, name)
            )
        } else if let Target::TypeParameter(scope, _) = site.target
            && fixed_name.is_some()
            && self.relative_scope(scope).is_some()
        {
            format!("{name}:{}", self.target(site.target, name))
        } else {
            self.target(site.target, name)
        };
        let result = if let Some(class) = site.super_class {
            format!("\0super:{}:{result}", self.target(class, "__class__"))
        } else {
            result
        };
        (result != raw).then_some(result)
    }

    fn identifier(&self, name: &mut ast::Identifier) {
        if let Some(replacement) = self.spelling(name.start().to_usize(), name.as_str()) {
            name.id = replacement.into();
        }
    }

    fn optional(&self, name: Option<&mut ast::Identifier>) {
        if let Some(name) = name {
            self.identifier(name);
        }
    }
}

impl Transformer for Rewrite<'_> {
    fn visit_stmt(&self, stmt: &mut ast::Stmt) {
        match stmt {
            ast::Stmt::FunctionDef(node) => self.identifier(&mut node.name),
            ast::Stmt::ClassDef(node) => self.identifier(&mut node.name),
            ast::Stmt::Global(node) => node.names.iter_mut().for_each(|name| self.identifier(name)),
            ast::Stmt::Nonlocal(node) => {
                node.names.iter_mut().for_each(|name| self.identifier(name))
            }
            _ => {}
        }
        transformer::walk_stmt(self, stmt);
    }

    fn visit_expr(&self, expr: &mut ast::Expr) {
        match expr {
            ast::Expr::Name(node) => {
                if let Some(replacement) = self.spelling(node.start().to_usize(), node.id.as_str())
                {
                    node.id = replacement.into();
                }
            }
            ast::Expr::Attribute(node) => self.identifier(&mut node.attr),
            _ => {}
        }
        transformer::walk_expr(self, expr);
    }

    fn visit_annotation(&self, expr: &mut ast::Expr) {
        if self
            .index
            .stringized_annotations
            .contains(&expr.start().to_usize())
        {
            // Tag the original AST without rebuilding CPython's annotation
            // strings. Otherwise even a name-free annotation like `-> 1`
            // would collide with its non-stringized counterpart.
            let range = expr.range();
            let marker = ast::Expr::Name(ast::ExprName {
                node_index: Default::default(),
                range,
                id: "\0stringized-annotation".into(),
                ctx: ast::ExprContext::Load,
            });
            let value = std::mem::replace(expr, marker.clone());
            *expr = ast::Expr::Tuple(ast::ExprTuple {
                node_index: Default::default(),
                range,
                elts: vec![marker, value],
                ctx: ast::ExprContext::Load,
                parenthesized: true,
            });
        } else {
            self.visit_expr(expr);
        }
    }

    fn visit_type_param(&self, param: &mut ast::TypeParam) {
        self.identifier(match param {
            ast::TypeParam::TypeVar(param) => &mut param.name,
            ast::TypeParam::TypeVarTuple(param) => &mut param.name,
            ast::TypeParam::ParamSpec(param) => &mut param.name,
        });
        transformer::walk_type_param(self, param);
    }

    fn visit_parameter(&self, parameter: &mut ast::Parameter) {
        self.identifier(&mut parameter.name);
        transformer::walk_parameter(self, parameter);
    }

    fn visit_alias(&self, alias: &mut ast::Alias) {
        let private_import = self
            .index
            .private_imports
            .get(&alias.name.start().to_usize());
        if let Some(name) = alias.asname.as_mut() {
            self.identifier(name);
            if let Some(class) = private_import {
                name.id = format!("\0private-import:{class}:{}", name.as_str()).into();
            }
        } else {
            let offset = alias.name.start().to_usize();
            let path = alias.name.as_str();
            let raw = path.split_once('.').map_or(path, |(head, _)| head);
            let spelling = self.spelling(offset, raw);
            // Mark implicit bindings distinctly: e.g. `import a.b` binds `a`,
            // whereas `import a.b as a` binds `a.b` to the name `a`.
            if let Some(class) = private_import {
                let binding = spelling.as_deref().unwrap_or(raw);
                alias.asname = Some(ast::Identifier::new(
                    format!("\0implicit-private-import:{class}:{binding}"),
                    alias.name.range,
                ));
            } else if let Some(binding) = spelling {
                alias.asname = Some(ast::Identifier::new(
                    format!("\0implicit-import:{binding}"),
                    alias.name.range,
                ));
            }
        }
    }

    fn visit_except_handler(&self, handler: &mut ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(node) = handler;
        self.optional(node.name.as_mut());
        transformer::walk_except_handler(self, handler);
    }

    fn visit_pattern(&self, pattern: &mut ast::Pattern) {
        self.optional(match pattern {
            ast::Pattern::MatchAs(node) => node.name.as_mut(),
            ast::Pattern::MatchStar(node) => node.name.as_mut(),
            ast::Pattern::MatchMapping(node) => node.rest.as_mut(),
            _ => None,
        });
        transformer::walk_pattern(self, pattern);
    }
}
