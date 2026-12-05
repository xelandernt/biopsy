//! Trace loop values to known database or HTTP operations.

mod apis;

use std::collections::HashMap;

use ruff_python_ast::helpers::ReturnStatementVisitor;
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
            helper_call: None,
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

struct HelperCall<'a> {
    scope: ScopeId,
    line: usize,
    name: &'a str,
}

struct Scan<'index, 'ast> {
    index: &'index Index<'ast>,
    scope: ScopeId,
    values: Values<'ast>,
    helper_call: Option<HelperCall<'ast>>,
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

    fn api_call(
        &self,
        callable: &Expr,
        symbol: Option<&Symbol<'_>>,
    ) -> Option<(&'static Api, String)> {
        if let Some(Symbol::External(path)) = symbol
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
        let symbol = match &*call.func {
            Expr::Name(_) | Expr::Attribute(_) => self.index.resolve(self.scope, &call.func),
            _ => None,
        };
        if let Some((api, method)) = self.api_call(&call.func, symbol.as_ref()) {
            if (!api.requires_await || awaited)
                && let Some(arguments) = api.arguments(&method)
                && let Some(source) = arguments
                    .iter()
                    .filter_map(|argument| argument.value(&call.arguments))
                    .find_map(|value| loop_value(value, &self.values.loop_values))
            {
                self.report(call, source, api, &method);
            }
        } else if self.helper_call.is_none()
            && let Some(Symbol::Function(id)) = symbol
        {
            self.follow_helper(call, id, awaited);
        }
    }

    fn report(&mut self, call: &ast::ExprCall, source: Origin<'_>, api: &Api, method: &str) {
        let module = self.index.module(self.scope);
        let io_site = (module.path.clone(), module.line(call));
        let (primary, related, via) = if let Some(helper) = &self.helper_call {
            (
                (self.index.module(helper.scope).path.clone(), helper.line),
                io_site,
                format!(" through {}()", helper.name),
            )
        } else {
            (io_site, (module.path.clone(), source.line), String::new())
        };
        self.findings.push((
            primary,
            format!(
                "loop value {} reaches {}.{method}(){via}, which can perform I/O per iteration",
                source.name, api.paths[0],
            ),
            related,
        ));
    }

    fn follow_helper(&mut self, call: &'ast ast::ExprCall, id: usize, awaited: bool) {
        let Some((scope, function)) = self.index.plain_function(id) else {
            return;
        };
        if function.is_async && !awaited {
            return;
        }
        let mut values = Values::default();
        let parameters = &function.parameters;
        for (position, parameter) in parameters.posonlyargs.iter().enumerate() {
            self.bind_argument(
                &mut values,
                &parameter.parameter,
                call.arguments.find_positional(position),
            );
        }
        for (position, parameter) in parameters.args.iter().enumerate() {
            self.bind_argument(
                &mut values,
                &parameter.parameter,
                call.arguments.find_argument_value(
                    parameter.parameter.name.as_str(),
                    parameters.posonlyargs.len() + position,
                ),
            );
        }
        for parameter in &parameters.kwonlyargs {
            self.bind_argument(
                &mut values,
                &parameter.parameter,
                call.arguments
                    .find_keyword(parameter.parameter.name.as_str())
                    .map(|keyword| &keyword.value),
            );
        }
        if values.loop_values.is_empty() {
            return;
        }
        let mut returns = ReturnStatementVisitor::default();
        returns.visit_body(&function.body);
        if returns.is_generator {
            return;
        }
        let mut helper = Scan {
            index: self.index,
            scope,
            values,
            helper_call: Some(HelperCall {
                scope: self.scope,
                line: self.index.module(self.scope).line(call),
                name: function.name.as_str(),
            }),
            findings: self.findings,
        };
        helper.suite(&function.body);
    }

    fn bind_argument(
        &self,
        values: &mut Values<'ast>,
        parameter: &'ast ast::Parameter,
        argument: Option<&Expr>,
    ) {
        if let Some(argument) = argument {
            let name = parameter.name.as_str();
            if let Some(origin) = loop_value(argument, &self.values.loop_values) {
                values.loop_values.insert(name, origin);
            }
            if let Some(api) = self.receiver(argument) {
                values.receivers.insert(name, api);
            }
        }
    }

    fn conditional_branch(&mut self, test: Option<&'ast Expr>, body: &'ast [Stmt]) -> bool {
        if let Some(test) = test {
            self.visit_expr(test);
        }
        if !matches!(test, Some(Expr::BooleanLiteral(value)) if !value.value) {
            self.visit_body(body);
        }
        !matches!(
            test,
            None | Some(Expr::BooleanLiteral(ast::ExprBooleanLiteral {
                value: true,
                ..
            }))
        )
    }

    fn suite(&mut self, body: &'ast [Stmt]) -> bool {
        for statement in body {
            self.visit_stmt(statement);
            if matches!(
                statement,
                Stmt::Return(_) | Stmt::Raise(_) | Stmt::Break(_) | Stmt::Continue(_)
            ) {
                return false;
            }
        }
        true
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
        self.bind_target(target, origin, receiver);
    }

    fn bind_target(
        &mut self,
        target: &'ast Expr,
        origin: Option<Origin<'ast>>,
        receiver: Option<&'static Api>,
    ) {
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
                let line = self.index.module(self.scope).line(node);
                let iterable_origin = loop_value(&node.iter, &original.loop_values);
                for name in targets.names {
                    self.values.loop_values.remove(name);
                    self.values.receivers.remove(name);
                    let origin = if self.helper_call.is_some() {
                        iterable_origin
                    } else {
                        Some(Origin { name, line })
                    };
                    if let Some(origin) = origin {
                        self.values.loop_values.insert(name, origin);
                    }
                }
                self.suite(&node.body);
                self.values = original;
                self.invalidate_statement(statement);
                self.visit_body(&node.orelse);
            }
            Stmt::If(node) => {
                if self.conditional_branch(Some(&node.test), &node.body) {
                    for clause in &node.elif_else_clauses {
                        if !self.conditional_branch(clause.test.as_ref(), &clause.body) {
                            break;
                        }
                    }
                }
                self.invalidate_statement(statement);
            }
            Stmt::Try(node) => {
                let original = self.values.clone();
                if self.suite(&node.body) {
                    self.visit_body(&node.orelse);
                }
                self.values = original;
                // The exact statement that raised is unknown. A name written
                // in the try may already have changed when the handler runs.
                let mut stores = IndirectStores::default();
                stores.visit_body(&node.body);
                self.invalidate(stores);
                for handler in &node.handlers {
                    self.visit_except_handler(handler);
                }
                self.invalidate_statement(statement);
                self.visit_body(&node.finalbody);
            }
            Stmt::With(node) => {
                let original = self.values.clone();
                for item in &node.items {
                    self.visit_expr(&item.context_expr);
                    if let Some(target) = &item.optional_vars {
                        self.bind_target(target, None, self.receiver(&item.context_expr));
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

    fn visit_except_handler(&mut self, handler: &'ast ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(node) = handler;
        let original = self.values.clone();
        if let Some(name) = &node.name {
            self.values.loop_values.remove(name.as_str());
            self.values.receivers.remove(name.as_str());
        }
        visitor::walk_except_handler(self, handler);
        self.values = original;
    }

    fn visit_match_case(&mut self, case: &'ast ast::MatchCase) {
        let original = self.values.clone();
        let mut stores = IndirectStores::default();
        stores.visit_pattern(&case.pattern);
        self.invalidate(stores);
        visitor::walk_match_case(self, case);
        self.values = original;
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
    if values.is_empty() {
        return None;
    }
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
