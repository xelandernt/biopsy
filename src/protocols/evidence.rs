//! Find typed usages that connect a concrete class to a protocol.

use std::collections::{BTreeMap, HashSet};

use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::Ranged;

use super::{ClassId, Index, ScopeId, ScopeKind, Symbol};

pub(super) struct Evidence<'index, 'ast> {
    pub(super) index: &'index Index<'ast>,
    pub(super) scope: ScopeId,
    pub(super) protocols: &'index HashSet<ClassId>,
    pub(super) pairs: BTreeMap<(ClassId, ClassId), Vec<Usage<'ast>>>,
    pub(super) referenced: HashSet<ClassId>,
    pub(super) track_references: bool,
}

pub(super) struct Usage<'a> {
    pub(super) file: usize,
    pub(super) line: usize,
    pub(super) annotation_scope: ScopeId,
    pub(super) annotation: &'a Expr,
}

impl<'ast> Evidence<'_, 'ast> {
    fn use_value(&mut self, annotation_scope: ScopeId, annotation: &'ast Expr, value: &Expr) {
        let Some(Symbol::Class(protocol)) = self.index.resolve(annotation_scope, annotation) else {
            return;
        };
        if !self.protocols.contains(&protocol) {
            return;
        }
        let Some(class) = self.constructed(self.scope, value) else {
            return;
        };
        let file = self.index.scopes[self.scope].file;
        let line = self.index.files[file].line(value);
        self.referenced.insert(protocol);
        self.pairs
            .entry((class, protocol))
            .or_default()
            .push(Usage {
                file,
                line,
                annotation_scope,
                annotation,
            });
    }

    fn constructed(&self, scope: ScopeId, value: &Expr) -> Option<ClassId> {
        if let Expr::Call(call) = value
            && let Some(Symbol::Class(class)) = self.index.resolve(scope, &call.func)
        {
            return Some(class);
        }
        if !matches!(value, Expr::Name(_)) {
            return None;
        }
        match self.index.resolve(scope, value)? {
            Symbol::Parameter(owner, annotation) => match self.index.resolve(owner, annotation)? {
                Symbol::Class(class) => Some(class),
                _ => None,
            },
            Symbol::Value(owner, initializer)
                if owner == scope && initializer.start() < value.start() =>
            {
                if let Expr::Call(call) = initializer
                    && let Some(Symbol::Class(class)) = self.index.resolve(owner, &call.func)
                {
                    Some(class)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn call(&mut self, expr: &'ast ast::ExprCall) {
        let Some(Symbol::Function(id)) = self.index.resolve(self.scope, &expr.func) else {
            return;
        };
        let function = &self.index.functions[id];
        // Resolve ordinary function calls. Attribute calls can bind a receiver
        // implicitly, so leave calls on class attributes to a type checker.
        if matches!(self.index.scopes[function.scope].kind, ScopeKind::Class) {
            return;
        }
        let parameters = &function.node.parameters;
        for (value, parameter) in expr
            .arguments
            .args
            .iter()
            .zip(parameters.posonlyargs.iter().chain(&parameters.args))
        {
            if matches!(value, Expr::Starred(_)) {
                break;
            }
            if let Some(annotation) = parameter.parameter.annotation.as_deref() {
                self.use_value(function.scope, annotation, value);
            }
        }
        for keyword in &expr.arguments.keywords {
            let Some(name) = &keyword.arg else { continue };
            if let Some(parameter) = parameters
                .args
                .iter()
                .chain(&parameters.kwonlyargs)
                .find(|parameter| parameter.parameter.name.as_str() == name.as_str())
                && let Some(annotation) = parameter.parameter.annotation.as_deref()
            {
                self.use_value(function.scope, annotation, &keyword.value);
            }
        }
    }
}

impl<'ast> Visitor<'ast> for Evidence<'_, 'ast> {
    fn visit_stmt(&mut self, stmt: &'ast Stmt) {
        match stmt {
            Stmt::FunctionDef(node) => {
                for parameter in node.parameters.iter_non_variadic_params() {
                    if let (Some(annotation), Some(default)) = (
                        parameter.parameter.annotation.as_deref(),
                        parameter.default.as_deref(),
                    ) {
                        self.use_value(self.scope, annotation, default);
                    }
                }
                self.visit_parameters(&node.parameters);
                if let Some(annotation) = &node.returns {
                    self.visit_annotation(annotation);
                }
                return;
            }
            Stmt::ClassDef(node) => {
                if let Some(arguments) = &node.arguments {
                    self.visit_arguments(arguments);
                }
                return;
            }
            Stmt::AnnAssign(node) => {
                if let Some(value) = &node.value {
                    self.use_value(self.scope, &node.annotation, value);
                }
            }
            Stmt::Return(node) => {
                if let ScopeKind::Function(id) = self.index.scopes[self.scope].kind
                    && let Some(annotation) = self.index.functions[id].node.returns.as_deref()
                    && let Some(value) = &node.value
                {
                    self.use_value(self.index.functions[id].scope, annotation, value);
                }
            }
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        if let Expr::Call(call) = expr {
            self.call(call);
        }
        if self.track_references
            && matches!(expr, Expr::Name(_) | Expr::Attribute(_))
            && let Some(Symbol::Class(id)) = self.index.resolve(self.scope, expr)
            && self.index.is_stdlib(id)
        {
            self.referenced.insert(id);
        }
        // These scopes can shadow a name used in an expression.
        if !matches!(
            expr,
            Expr::Lambda(_)
                | Expr::ListComp(_)
                | Expr::SetComp(_)
                | Expr::DictComp(_)
                | Expr::Generator(_)
        ) {
            visitor::walk_expr(self, expr);
        }
    }

    fn visit_annotation(&mut self, expr: &'ast Expr) {
        if self.track_references
            && matches!(expr, Expr::StringLiteral(_))
            && let Some(Symbol::Class(id)) = self.index.resolve(self.scope, expr)
            && self.index.is_stdlib(id)
        {
            self.referenced.insert(id);
        }
        visitor::walk_annotation(self, expr);
    }
}
