use ruff_python_ast::helpers::is_docstring_stmt;
use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Stmt};
use ruff_text_size::{Ranged, TextRange};

pub(super) fn count(source: &str, body: &[Stmt], tokens: &[Token]) -> usize {
    let mut docstrings = Docstrings {
        tokens,
        excluded: Vec::new(),
    };
    docstrings.add(body);
    docstrings.visit_body(body);
    let mut excluded = docstrings.excluded;
    excluded.extend(
        tokens
            .iter()
            .filter(|token| token.kind() == TokenKind::Comment)
            .map(Ranged::range),
    );
    excluded.sort_unstable_by_key(Ranged::start);

    // Scan the visible portions of each line. Keep any exclusion that spans
    // the line break so it also masks the start of the next line.
    let mut excluded = excluded.into_iter().peekable();
    let mut offset = 0;
    source
        .split_inclusive('\n')
        .filter(|line| {
            let mut cursor = offset;
            offset += line.len();
            let mut contains_code = false;
            while let Some(range) = excluded.peek() {
                let start = range.start().to_usize();
                if start >= offset {
                    break;
                }
                if cursor < start {
                    contains_code |= has_text(&source[cursor..start]);
                }
                let end = range.end().to_usize();
                cursor = cursor.max(end);
                if end > offset {
                    break;
                }
                excluded.next();
            }
            contains_code || (cursor < offset && has_text(&source[cursor..offset]))
        })
        .count()
}

fn has_text(source: &str) -> bool {
    !source.trim().is_empty()
}

struct Docstrings<'a> {
    tokens: &'a [Token],
    excluded: Vec<TextRange>,
}

impl Docstrings<'_> {
    fn add(&mut self, body: &[Stmt]) {
        if let Some(first) = body.first().filter(|stmt| is_docstring_stmt(stmt)) {
            let range = first.range();
            let next = self
                .tokens
                .partition_point(|token| token.start() < range.end());
            // A semicolon separating the docstring from the next statement
            // does not occupy a line on its own.
            let end = self
                .tokens
                .get(next)
                .filter(|token| token.kind() == TokenKind::Semi)
                .map_or(range.end(), Ranged::end);
            self.excluded.push(TextRange::new(range.start(), end));
        }
    }
}

impl<'a> Visitor<'a> for Docstrings<'_> {
    fn visit_stmt(&mut self, stmt: &'a Stmt) {
        match stmt {
            Stmt::FunctionDef(function) => self.add(&function.body),
            Stmt::ClassDef(class) => self.add(&class.body),
            _ => {}
        }
        visitor::walk_stmt(self, stmt);
    }

    // Definitions live in statement suites. Their expressions cannot contain
    // a class or function definition with a docstring.
    fn visit_expr(&mut self, _expr: &'a ast::Expr) {}
}
