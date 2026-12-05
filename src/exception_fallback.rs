//! Detect empty results shared by an exception handler and a normal return.

use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Expr, Stmt};
use ruff_text_size::Ranged;

pub(super) fn findings(body: &[Stmt], source: &str) -> Vec<(usize, String, usize)> {
    let mut scan = Scan {
        source,
        in_function: false,
        findings: Vec::new(),
    };
    scan.visit_body(body);
    scan.findings
}

struct Scan<'a> {
    source: &'a str,
    in_function: bool,
    findings: Vec<(usize, String, usize)>,
}

impl Scan<'_> {
    fn check(&mut self, statement: &ast::StmtTry, continuation: &[Stmt]) {
        if statement.is_star
            || statement.handlers.is_empty()
            || has_control_exit(&statement.finalbody)
        {
            return;
        }
        let mut normal = Vec::new();
        if empty_returns(&statement.body, &mut normal)
            && empty_returns(&statement.orelse, &mut normal)
        {
            // Look at the first statement reached after the try. Later returns
            // can belong to unrelated work in a long function.
            empty_returns(&continuation[..continuation.len().min(1)], &mut normal);
        }
        if normal.is_empty() {
            return;
        }
        for handler in &statement.handlers {
            let ast::ExceptHandler::ExceptHandler(handler) = handler;
            let label = handler.type_.as_deref().map_or_else(
                || "bare except".to_owned(),
                |expr| {
                    let range = expr.range();
                    format!(
                        "except {}",
                        self.source[range.start().to_usize()..range.end().to_usize()]
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                    )
                },
            );
            let mut caught = Vec::new();
            empty_returns(&handler.body, &mut caught);
            for (value, offset) in caught {
                if let Some((_, normal_offset)) = normal.iter().find(|(other, _)| *other == value) {
                    self.findings.push((
                        offset,
                        format!("{label} returns {value}, which is also returned on a normal path"),
                        *normal_offset,
                    ));
                }
            }
        }
    }
}

impl<'ast> Visitor<'ast> for Scan<'_> {
    fn visit_body(&mut self, body: &'ast [Stmt]) {
        for (index, statement) in body.iter().enumerate() {
            if self.in_function
                && let Stmt::Try(node) = statement
            {
                self.check(node, &body[index + 1..]);
            }
            self.visit_stmt(statement);
            if exits_suite(statement) {
                break;
            }
        }
    }

    fn visit_stmt(&mut self, statement: &'ast Stmt) {
        match statement {
            Stmt::FunctionDef(node) => {
                let previous = std::mem::replace(&mut self.in_function, true);
                self.visit_body(&node.body);
                self.in_function = previous;
            }
            Stmt::ClassDef(node) => {
                let previous = std::mem::replace(&mut self.in_function, false);
                self.visit_body(&node.body);
                self.in_function = previous;
            }
            Stmt::If(node) => visit_branches(node, |body| self.visit_body(body)),
            _ => visitor::walk_stmt(self, statement),
        }
    }
}

// Collect returns and indicate whether a supported path can fall through.
fn empty_returns(body: &[Stmt], returns: &mut Vec<(&'static str, usize)>) -> bool {
    for statement in body {
        match statement {
            Stmt::Return(node) => {
                let literal = match node.value.as_deref() {
                    Some(Expr::NoneLiteral(_)) => Some("None"),
                    Some(Expr::List(value)) if value.elts.is_empty() => Some("[]"),
                    Some(Expr::Dict(value)) if value.items.is_empty() => Some("{}"),
                    Some(Expr::Tuple(value)) if value.elts.is_empty() => Some("()"),
                    Some(Expr::StringLiteral(value)) if value.value.to_str().is_empty() => {
                        Some("\"\"")
                    }
                    _ => None,
                };
                if let Some(literal) = literal {
                    returns.push((literal, node.start().to_usize()));
                }
                return false;
            }
            Stmt::If(node) => {
                let mut falls_through = false;
                visit_branches(node, |branch| {
                    falls_through |= empty_returns(branch, returns);
                });
                if !falls_through {
                    return false;
                }
            }
            _ if is_control_exit(statement) => return false,
            Stmt::Try(_) | Stmt::With(_) | Stmt::For(_) | Stmt::While(_) | Stmt::Match(_) => {
                return false;
            }
            _ => {}
        }
    }
    true
}

fn visit_branches<'a>(node: &'a ast::StmtIf, mut branch: impl FnMut(&'a [Stmt])) {
    let branches = std::iter::once((Some(node.test.as_ref()), node.body.as_slice())).chain(
        node.elif_else_clauses
            .iter()
            .map(|clause| (clause.test.as_ref(), clause.body.as_slice())),
    );
    for (test, body) in branches {
        if matches!(test, Some(Expr::BooleanLiteral(value)) if !value.value) {
            continue;
        }
        branch(body);
        if matches!(
            test,
            None | Some(Expr::BooleanLiteral(ast::ExprBooleanLiteral {
                value: true,
                ..
            }))
        ) {
            return;
        }
    }
    branch(&[]);
}

fn exits_suite(statement: &Stmt) -> bool {
    if let Stmt::If(node) = statement {
        let mut exits = true;
        visit_branches(node, |body| exits &= body.iter().any(exits_suite));
        exits
    } else {
        is_control_exit(statement)
    }
}

fn is_control_exit(statement: &Stmt) -> bool {
    matches!(
        statement,
        Stmt::Return(_) | Stmt::Raise(_) | Stmt::Break(_) | Stmt::Continue(_)
    )
}

fn has_control_exit(body: &[Stmt]) -> bool {
    #[derive(Default)]
    struct Exit(bool);
    impl<'ast> Visitor<'ast> for Exit {
        fn visit_stmt(&mut self, statement: &'ast Stmt) {
            if is_control_exit(statement) {
                self.0 = true;
            } else if !self.0 {
                match statement {
                    Stmt::FunctionDef(_) | Stmt::ClassDef(_) => (),
                    Stmt::If(node) => visit_branches(node, |body| self.visit_body(body)),
                    _ => visitor::walk_stmt(self, statement),
                }
            }
        }
    }
    let mut exit = Exit::default();
    exit.visit_body(body);
    exit.0
}
