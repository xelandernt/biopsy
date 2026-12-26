//! Find blocking calls that async functions reach through synchronous helpers.
//!
//! Ruff's `ASYNC` rules report blocking calls written in the async function
//! itself. They look at one function at a time, so they miss the ones in a helper.

use std::collections::HashMap;

use ruff_python_ast::helpers::ReturnStatementVisitor;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Expr, Stmt};

use crate::protocols::{Index, IndirectStores, Module, ScopeId, Symbol};
use crate::scan::ReviewFinding;

/// The longest chain of helpers to follow. With each further helper, the async
/// function is less likely to actually reach the blocking call.
const MAX_HELPERS: usize = 3;

const HTTP_CALLS: &[&str] = &[
    "delete", "get", "head", "options", "patch", "post", "put", "request",
];

/// Functions that hold the thread until a reply, a process, or a timer is done.
/// Ruff reports each of them when an async function calls it directly.
const BLOCKING_CALLS: &[(&str, &[&str])] = &[
    ("httpx", HTTP_CALLS),
    ("os", &["system"]),
    ("requests", HTTP_CALLS),
    (
        "subprocess",
        &[
            "call",
            "check_call",
            "check_output",
            "getoutput",
            "getstatusoutput",
            "run",
        ],
    ),
    ("time", &["sleep"]),
    ("urllib.request", &["urlopen"]),
];

/// How a helper reaches a blocking call.
struct Route {
    /// For example, `outer() -> inner() calls time.sleep()`.
    steps: String,
    site: (String, usize),
}

pub(super) fn findings(modules: &[Module]) -> Vec<ReviewFinding> {
    let index = Index::new(modules.iter().collect());
    let routes = routes(&index);
    let mut findings = Vec::new();
    for (_, scope, function) in index.functions() {
        if !function.is_async {
            continue;
        }
        for call in calls(&function.body) {
            if let Some(Symbol::Function(helper)) = callee(&index, scope, call)
                && let Some(route) = routes.get(&helper)
            {
                findings.push((
                    site(&index, scope, call),
                    format!(
                        "async {}() can block the event loop: {}",
                        function.name, route.steps
                    ),
                    route.site.clone(),
                ));
            }
        }
    }
    findings
}

/// Find the shortest route for each helper that reaches a blocking call.
fn routes(index: &Index<'_>) -> HashMap<usize, Route> {
    let mut routes = HashMap::new();
    let mut callers: HashMap<usize, Vec<(usize, &str)>> = HashMap::new();
    let mut found = Vec::new();
    for (id, _, _) in index.functions() {
        let Some((scope, function)) = index.plain_function(id) else {
            continue;
        };
        if function.is_async || is_generator(function) {
            continue;
        }
        let name = function.name.as_str();
        for call in calls(&function.body) {
            match callee(index, scope, call) {
                Some(Symbol::Function(helper)) => {
                    callers.entry(helper).or_default().push((id, name));
                }
                Some(Symbol::External(path)) if is_blocking(&path) => {
                    routes.entry(id).or_insert_with(|| {
                        found.push(id);
                        Route {
                            steps: format!("{name}() calls {path}()"),
                            site: site(index, scope, call),
                        }
                    });
                }
                _ => {}
            }
        }
    }
    // Go back one caller at a time, so the first route found is the shortest.
    for _ in 1..MAX_HELPERS {
        for helper in std::mem::take(&mut found) {
            for &(caller, name) in callers.get(&helper).into_iter().flatten() {
                if routes.contains_key(&caller) {
                    continue;
                }
                let route = &routes[&helper];
                let route = Route {
                    steps: format!("{name}() -> {}", route.steps),
                    site: route.site.clone(),
                };
                routes.insert(caller, route);
                found.push(caller);
            }
        }
    }
    routes
}

fn is_blocking(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(module, name)| {
        BLOCKING_CALLS
            .iter()
            .any(|(known, names)| *known == module && names.contains(&name))
    })
}

fn is_generator(function: &ast::StmtFunctionDef) -> bool {
    let mut returns = ReturnStatementVisitor::default();
    returns.visit_body(&function.body);
    returns.is_generator
}

fn callee<'a>(index: &Index<'a>, scope: ScopeId, call: &ast::ExprCall) -> Option<Symbol<'a>> {
    match &*call.func {
        Expr::Name(_) | Expr::Attribute(_) => index.resolve(scope, &call.func),
        _ => None,
    }
}

fn site(index: &Index<'_>, scope: ScopeId, call: &ast::ExprCall) -> (String, usize) {
    let module = index.module(scope);
    (module.path.clone(), module.line(call))
}

/// Collect the calls that run as part of the function itself.
fn calls(body: &[Stmt]) -> Vec<&ast::ExprCall> {
    let mut calls = Calls::default();
    calls.visit_body(body);
    calls.found
}

#[derive(Default)]
struct Calls<'a> {
    found: Vec<&'a ast::ExprCall>,
    /// Names bound by the comprehensions around the current expression. They
    /// hide the functions and modules that have the same name.
    hidden: Vec<&'a str>,
}

impl Calls<'_> {
    fn is_hidden(&self, mut function: &Expr) -> bool {
        while let Expr::Attribute(attribute) = function {
            function = &attribute.value;
        }
        matches!(function, Expr::Name(name) if self.hidden.contains(&name.id.as_str()))
    }
}

impl<'a> Visitor<'a> for Calls<'a> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        if !matches!(statement, Stmt::FunctionDef(_) | Stmt::ClassDef(_)) {
            visitor::walk_stmt(self, statement);
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            // These run later, if at all.
            Expr::Lambda(_) | Expr::Generator(_) => {}
            Expr::ListComp(_) | Expr::SetComp(_) | Expr::DictComp(_) => {
                let outer = self.hidden.len();
                visitor::walk_expr(self, expr);
                self.hidden.truncate(outer);
            }
            _ => {
                if let Expr::Call(call) = expr
                    && !self.is_hidden(&call.func)
                {
                    self.found.push(call);
                }
                visitor::walk_expr(self, expr);
            }
        }
    }

    fn visit_comprehension(&mut self, comprehension: &'a ast::Comprehension) {
        self.visit_expr(&comprehension.iter);
        let mut targets = IndirectStores::default();
        targets.visit_expr(&comprehension.target);
        self.hidden.extend(targets.names);
        for condition in &comprehension.ifs {
            self.visit_expr(condition);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::BLOCKING_CALLS;

    #[test]
    fn documented_calls_match_the_code() {
        let source = include_str!("../docs/async-blocking.md");
        let (_, documented) = source.split_once("<!-- calls:start -->\n").unwrap();
        let (documented, _) = documented.split_once("<!-- calls:end -->").unwrap();
        let rows: Vec<_> = BLOCKING_CALLS
            .iter()
            .map(|(module, names)| format!("| `{module}` | `{}` |", names.join("`, `")))
            .collect();
        assert_eq!(
            documented
                .lines()
                .filter(|line| line.starts_with("| `"))
                .collect::<Vec<_>>(),
            rows,
        );
    }
}
