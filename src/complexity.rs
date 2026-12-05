use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, BoolOp, Expr, Stmt};

pub(super) fn score(body: &[Stmt]) -> usize {
    let mut scorer = Scorer { score: 0, depth: 0 };
    scorer.visit_body(body);
    scorer.score
}

struct Scorer {
    score: usize,
    depth: usize,
}

impl Scorer {
    fn add_branch(&mut self) {
        self.score += 1 + self.depth;
    }

    fn nested(&mut self, visit: impl FnOnce(&mut Self)) {
        self.depth += 1;
        visit(self);
        self.depth -= 1;
    }

    fn visit_else(&mut self, body: &[Stmt]) {
        if !body.is_empty() {
            self.score += 1;
            self.nested(|scorer| scorer.visit_body(body));
        }
    }

    // Ruff groups same-operator runs and represents precedence and grouping
    // with nested BoolOp nodes. Read the operators in source order.
    fn visit_boolean(&mut self, expression: &Expr, previous: &mut Option<BoolOp>) {
        let Expr::BoolOp(boolean) = expression else {
            self.visit_expr(expression);
            return;
        };
        let mut values = boolean.values.iter();
        if let Some(first) = values.next() {
            self.visit_boolean(first, previous);
        }
        for value in values {
            if *previous != Some(boolean.op) {
                self.score += 1;
                *previous = Some(boolean.op);
            }
            self.visit_boolean(value, previous);
        }
    }
}

impl<'a> Visitor<'a> for Scorer {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::If(node) => {
                self.add_branch();
                self.visit_expr(&node.test);
                self.nested(|scorer| scorer.visit_body(&node.body));
                for clause in &node.elif_else_clauses {
                    if let Some(test) = &clause.test {
                        self.visit_expr(test);
                    }
                    self.visit_else(&clause.body);
                }
            }
            Stmt::For(node) => {
                self.add_branch();
                self.visit_expr(&node.iter);
                self.visit_expr(&node.target);
                self.nested(|scorer| scorer.visit_body(&node.body));
                self.visit_else(&node.orelse);
            }
            Stmt::While(node) => {
                self.add_branch();
                self.visit_expr(&node.test);
                self.nested(|scorer| scorer.visit_body(&node.body));
                self.visit_else(&node.orelse);
            }
            Stmt::Match(node) => {
                self.add_branch();
                self.visit_expr(&node.subject);
                self.nested(|scorer| {
                    for case in &node.cases {
                        scorer.visit_match_case(case);
                    }
                });
            }
            Stmt::Try(node) => {
                self.visit_body(&node.body);
                for handler in &node.handlers {
                    let ast::ExceptHandler::ExceptHandler(handler) = handler;
                    self.add_branch();
                    if let Some(exception) = &handler.type_ {
                        self.visit_expr(exception);
                    }
                    self.nested(|scorer| scorer.visit_body(&handler.body));
                }
                self.visit_else(&node.orelse);
                self.visit_body(&node.finalbody);
            }
            // The scanner assigns nested named functions their own findings.
            Stmt::FunctionDef(_) => {}
            _ => visitor::walk_stmt(self, stmt),
        }
    }

    fn visit_expr(&mut self, expr: &'a Expr) {
        match expr {
            Expr::BoolOp(_) => self.visit_boolean(expr, &mut None),
            Expr::If(_) => {
                self.add_branch();
                self.nested(|scorer| visitor::walk_expr(scorer, expr));
            }
            Expr::Lambda(lambda) => {
                if let Some(parameters) = &lambda.parameters {
                    self.visit_parameters(parameters);
                }
                self.nested(|scorer| scorer.visit_expr(&lambda.body));
            }
            _ => visitor::walk_expr(self, expr),
        }
    }
}
