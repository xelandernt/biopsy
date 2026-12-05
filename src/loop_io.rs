//! Trace loop values to known database or HTTP operations.

mod apis;

use std::collections::HashMap;

use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Expr, Stmt};

use crate::protocols::{Index, IndirectStores, Module, ScopeId, Symbol};
use crate::scan::ReviewFinding;

use apis::Api;

pub(super) fn findings(modules: &[Module]) -> Vec<ReviewFinding> {
    let index = Index::new(modules.iter().collect());
    let mut findings = Vec::new();
    for (scope, body) in index.suites() {
        let mut scan = Scan {
            index: &index,
            scope,
            values: Values::default(),
            findings: &mut findings,
        };
        scan.visit_body(body);
    }
    findings
}

#[derive(Clone, Default)]
struct Values<'a> {
    loop_values: HashMap<&'a str, Origin<'a>>,
    receivers: HashMap<&'a str, &'static Api>,
}

#[derive(Clone, Copy)]
struct Origin<'a> {
    name: &'a str,
    line: usize,
}

struct Scan<'index, 'ast> {
    index: &'index Index<'ast>,
    scope: ScopeId,
    values: Values<'ast>,
    findings: &'index mut Vec<ReviewFinding>,
}

impl<'ast> Scan<'_, 'ast> {
    fn receiver(&self, expr: &Expr) -> Option<&'static Api> {
        match expr {
            Expr::Call(call) => self.constructor(self.scope, call),
            Expr::Name(name) => self
                .values
                .receivers
                .get(name.id.as_str())
                .copied()
                .or_else(|| match self.index.resolve(self.scope, expr)? {
                    Symbol::Parameter(owner, annotation) => {
                        let Symbol::External(path) = self.index.resolve(owner, annotation)? else {
                            return None;
                        };
                        apis::api(&path, true)
                    }
                    _ => None,
                }),
            _ => None,
        }
    }

    fn constructor(&self, scope: ScopeId, call: &ast::ExprCall) -> Option<&'static Api> {
        let Symbol::External(path) = self.index.resolve(scope, &call.func)? else {
            return None;
        };
        apis::api(&path, true)
    }

    fn api_call(&self, callable: &Expr) -> Option<(&'static Api, String)> {
        if let Some(Symbol::External(path)) = self.index.resolve(self.scope, callable)
            && let Some((module, method)) = path.rsplit_once('.')
            && let Some(api) = apis::api(module, false)
        {
            return Some((api, method.to_owned()));
        }
        let Expr::Attribute(attribute) = callable else {
            return None;
        };
        Some((self.receiver(&attribute.value)?, attribute.attr.to_string()))
    }

    fn call(&mut self, call: &'ast ast::ExprCall, awaited: bool) {
        if self.values.loop_values.is_empty() {
            return;
        }
        if let Some((api, method)) = self.api_call(&call.func)
            && (!api.requires_await || awaited)
            && let Some(arguments) = api.arguments(&method)
            && let Some(source) = arguments
                .iter()
                .filter_map(|argument| argument.value(&call.arguments))
                .find_map(|value| loop_value(value, &self.values.loop_values))
        {
            let module = self.index.module(self.scope);
            let line = module.line(call);
            self.findings.push((
                (module.path.clone(), line),
                format!(
                    "loop value {} reaches {}.{method}(), which can perform I/O per iteration",
                    source.name, api.paths[0],
                ),
                (module.path.clone(), source.line),
            ));
        }
    }

    fn suite(&mut self, body: &'ast [Stmt]) {
        for statement in body {
            self.visit_stmt(statement);
            if matches!(
                statement,
                Stmt::Return(_) | Stmt::Raise(_) | Stmt::Break(_) | Stmt::Continue(_)
            ) {
                break;
            }
        }
    }

    fn invalidate(&mut self, stores: IndirectStores<'ast>) {
        for name in stores.names {
            self.values.loop_values.remove(name);
            self.values.receivers.remove(name);
        }
    }

    fn assign(&mut self, target: &'ast Expr, value: &'ast Expr) {
        let origin = loop_value(value, &self.values.loop_values);
        let receiver = self.receiver(value);
        let mut stores = IndirectStores::default();
        stores.visit_expr(target);
        self.invalidate(stores);
        if let Expr::Name(target) = target {
            let name = target.id.as_str();
            if let Some(origin) = origin {
                self.values.loop_values.insert(name, origin);
            }
            if let Some(receiver) = receiver {
                self.values.receivers.insert(name, receiver);
            }
        }
    }
}

impl<'ast> Visitor<'ast> for Scan<'_, 'ast> {
    fn visit_body(&mut self, body: &'ast [Stmt]) {
        let original = self.values.clone();
        self.suite(body);
        self.values = original;
    }

    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        match statement {
            Stmt::FunctionDef(_) | Stmt::ClassDef(_) => (),
            Stmt::For(node) => {
                self.visit_expr(&node.iter);
                let original = self.values.clone();
                let mut targets = IndirectStores::default();
                targets.visit_expr(&node.target);
                for name in targets.names {
                    let line = self.index.module(self.scope).line(node);
                    self.values.loop_values.insert(name, Origin { name, line });
                    self.values.receivers.remove(name);
                }
                self.suite(&node.body);
                self.values = original;
                self.invalidate_statement(statement);
                self.visit_body(&node.orelse);
            }
            Stmt::With(node) => {
                let original = self.values.clone();
                for item in &node.items {
                    self.visit_expr(&item.context_expr);
                    if let Some(target) = &item.optional_vars {
                        self.assign(target, &item.context_expr);
                    }
                }
                self.suite(&node.body);
                self.values = original;
                self.invalidate_statement(statement);
            }
            Stmt::Assign(node) => {
                self.visit_expr(&node.value);
                for target in &node.targets {
                    self.visit_expr(target);
                }
                // Keep chained assignment conservative when a target is also
                // used in the value expression.
                if let [target] = node.targets.as_slice() {
                    self.assign(target, &node.value);
                } else {
                    self.invalidate_statement(statement);
                }
            }
            Stmt::AnnAssign(node) => {
                if let Some(value) = &node.value {
                    self.visit_expr(value);
                    self.visit_expr(&node.target);
                    self.assign(&node.target, value);
                }
            }
            _ => {
                visitor::walk_stmt(self, statement);
                self.invalidate_statement(statement);
            }
        }
    }

    fn visit_expr(&mut self, expr: &'ast Expr) {
        match expr {
            Expr::Await(node) if let Expr::Call(call) = &*node.value => {
                self.call(call, true);
                visitor::walk_expr(self, &node.value);
            }
            Expr::Call(call) => {
                self.call(call, false);
                visitor::walk_expr(self, expr);
            }
            Expr::Lambda(_)
            | Expr::Generator(_)
            | Expr::ListComp(_)
            | Expr::SetComp(_)
            | Expr::DictComp(_) => (),
            _ => visitor::walk_expr(self, expr),
        }
    }
}

impl<'ast> Scan<'_, 'ast> {
    fn invalidate_statement(&mut self, statement: &'ast Stmt) {
        if self.values.loop_values.is_empty() && self.values.receivers.is_empty() {
            return;
        }
        let mut stores = IndirectStores::default();
        stores.visit_stmt(statement);
        self.invalidate(stores);
    }
}

fn loop_value<'a>(expr: &Expr, values: &HashMap<&str, Origin<'a>>) -> Option<Origin<'a>> {
    struct Trace<'a, 'values> {
        values: &'values HashMap<&'values str, Origin<'a>>,
        found: Option<Origin<'a>>,
    }
    impl<'ast> Visitor<'ast> for Trace<'_, '_> {
        fn visit_expr(&mut self, expr: &'ast Expr) {
            if self.found.is_some() {
                return;
            }
            match expr {
                Expr::Name(node) if node.ctx == ast::ExprContext::Load => {
                    self.found = self.values.get(node.id.as_str()).copied();
                }
                Expr::Lambda(_)
                | Expr::Generator(_)
                | Expr::ListComp(_)
                | Expr::SetComp(_)
                | Expr::DictComp(_) => (),
                _ => visitor::walk_expr(self, expr),
            }
        }
    }
    let mut trace = Trace {
        values,
        found: None,
    };
    trace.visit_expr(expr);
    trace.found
}
