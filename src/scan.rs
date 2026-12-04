//! File parsing, candidate discovery, and collision-safe grouping.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, PythonVersion};
use ruff_python_parser::lexer::lex;
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_text_size::Ranged;

use crate::{
    key,
    scope::ScopeIndex,
    similarity::{self, TokenInterner},
};

pub(super) type Diagnostic = (usize, String);
pub(super) type Occurrence = (Arc<str>, usize, String);
struct Candidate {
    occurrences: Vec<Occurrence>,
    tokens: Option<Arc<[usize]>>,
}

pub(super) struct Scanner<S = RandomState> {
    by_key: HashMap<Box<[u8]>, Candidate, S>,
    interner: Option<TokenInterner>,
}

impl Default for Scanner {
    fn default() -> Self {
        Self::new(false)
    }
}

impl Scanner {
    pub(super) fn new(compare_similar: bool) -> Self {
        Self {
            by_key: HashMap::new(),
            interner: compare_similar.then(TokenInterner::default),
        }
    }
}

impl<S: BuildHasher> Scanner<S> {
    pub(super) fn add_file(&mut self, path: &str, source: &str) -> Vec<Diagnostic> {
        if let Some(offset) = source.find('\0') {
            let prefix = &source.as_bytes()[..offset];
            // Count CRLF once and treat a bare CR as a physical line break too.
            let line = 1 + prefix
                .iter()
                .enumerate()
                .filter(|&(i, &byte)| {
                    byte == b'\n' || (byte == b'\r' && prefix.get(i + 1) != Some(&b'\n'))
                })
                .count();
            return vec![(line, "source contains a NUL byte".into())];
        }
        if u32::try_from(source.len()).is_err() {
            return vec![(1, "source is too large to parse".into())];
        }
        let source = if source.contains('\r') {
            Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(source)
        };
        if exceeds_nesting_budget(&source) {
            // Ruff 0.0.10's public lexer exposes kinds but not ranges. Newline
            // tokens alone miss line breaks inside strings and explicit joins.
            return vec![(1, "source exceeds the scanner's nesting budget".into())];
        }
        let newlines: Vec<_> = source
            .match_indices('\n')
            .map(|(offset, _)| offset)
            .collect();
        let line = |offset| newlines.partition_point(|&newline| newline < offset) + 1;
        let parsed = parse_unchecked(
            &source,
            ParseOptions::from(Mode::Module).with_target_version(PythonVersion::PY314),
        );
        let mut diagnostics: Vec<_> = parsed
            .errors()
            .iter()
            .map(|error| (line(error.start().to_usize()), error.to_string()))
            .chain(
                parsed
                    .unsupported_syntax_errors()
                    .iter()
                    .map(|error| (line(error.start().to_usize()), error.to_string())),
            )
            .collect();
        if !diagnostics.is_empty() {
            diagnostics.sort_unstable();
            diagnostics.dedup();
            return diagnostics;
        }
        let Some(parsed) = parsed.try_into_module() else {
            return vec![(1, "expected a Python module".into())];
        };
        let scope = ScopeIndex::new(&parsed.syntax().body);
        let path: Arc<str> = Arc::from(path);
        let mut collector = Collector {
            source: &source,
            parents: Vec::new(),
            function: |definition: &ast::StmtFunctionDef, qualified| {
                let mut normalized = definition.clone();
                match scope.normalize(&mut normalized) {
                    Ok(()) => {
                        let (key, tokens) =
                            key::encode_function(&normalized, &source, self.interner.as_mut());
                        self.by_key
                            .entry(key)
                            .or_insert_with(|| Candidate {
                                occurrences: Vec::new(),
                                tokens: self.interner.is_some().then(|| tokens.into()),
                            })
                            .occurrences
                            .push((
                                Arc::clone(&path),
                                line(def_offset(definition, parsed.tokens())),
                                qualified,
                            ));
                    }
                    Err(error) => diagnostics.push((line(error.offset), error.message)),
                }
            },
        };
        collector.visit_body(&parsed.syntax().body);
        diagnostics.sort_unstable();
        diagnostics.dedup();
        diagnostics
    }

    pub(super) fn groups(&self) -> Vec<Vec<Occurrence>> {
        let mut groups: Vec<_> = self
            .by_key
            .values()
            .filter(|candidate| candidate.occurrences.len() > 1)
            .map(|candidate| candidate.occurrences.clone())
            .collect();
        for group in &mut groups {
            group.sort_unstable();
        }
        groups.sort_unstable_by(|a, b| a[0].cmp(&b[0]));
        groups
    }

    pub(super) fn similarity_search(
        &self,
        threshold: u8,
    ) -> (Vec<Vec<Occurrence>>, similarity::Search) {
        if self.interner.is_none() {
            return (Vec::new(), similarity::Search::new(Vec::new()));
        }
        let mut candidates: Vec<_> = self
            .by_key
            .values()
            .filter_map(|candidate| {
                let tokens = candidate.tokens.as_ref()?;
                Some((
                    tokens.len(),
                    candidate.occurrences.iter().min(),
                    candidate,
                    tokens,
                ))
            })
            .collect();
        candidates.sort_unstable_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
        let (groups, profiles) = candidates
            .into_iter()
            .map(|(_, _, candidate, tokens)| {
                (
                    candidate.occurrences.clone(),
                    similarity::Profile::new(Arc::clone(tokens), threshold),
                )
            })
            .unzip();
        (groups, similarity::Search::new(profiles))
    }
}

/// Apply a conservative structural budget *before* Ruff builds an AST. Its
/// parser can build deep trees iteratively (e.g. `a + b + c + ...`), but even
/// rejecting such a tree after parsing would recursively drop it. Ruff can
/// also discard subtrees during error recovery, before handing us the AST.
fn exceeds_nesting_budget(source: &str) -> bool {
    const BUDGET: usize = 256;
    // Nested suites add AST levels even when their headers are on separate
    // logical lines. Cover compound nodes and wrappers (e.g. `match`/`case`,
    // `try`/handler, and `if`/`elif`) with room to spare.
    const SUITE_COST: usize = 4;
    let mut lexer = lex(source, Mode::Module);
    let mut suite_cost: usize = 0;
    let mut line_cost = 0;
    loop {
        match lexer.next_token() {
            TokenKind::EndOfFile => return false,
            TokenKind::Indent => suite_cost += SUITE_COST,
            TokenKind::Dedent => suite_cost = suite_cost.saturating_sub(SUITE_COST),
            TokenKind::Newline => line_cost = 0,
            // Leaves and separators do not extend a chain. A colon separates
            // fields of a construct whose opener, keyword, or suite already
            // costs budget (dicts, slices, lambdas, format specs, blocks).
            // Do not reset at commas or physical newlines: in a lambda
            // header or during recovery they need not end the construct.
            TokenKind::Name
            | TokenKind::Int
            | TokenKind::Float
            | TokenKind::Complex
            | TokenKind::String
            | TokenKind::None
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Ellipsis
            | TokenKind::Colon
            | TokenKind::Comma
            | TokenKind::Comment
            | TokenKind::NonLogicalNewline => (),
            _ => line_cost += 1,
        }
        if suite_cost + line_cost > BUDGET {
            return true;
        }
    }
}

/// The AST range can start on a decorator; the `def` token is before the name.
fn def_offset(definition: &ast::StmtFunctionDef, tokens: &[Token]) -> usize {
    let name = definition.name.start();
    let end = tokens.partition_point(|token| token.start() < name);
    tokens[..end]
        .iter()
        .rev()
        .take_while(|token| token.start() >= definition.start())
        .find(|token| token.kind() == TokenKind::Def)
        .map_or_else(
            || definition.start().to_usize(),
            |token| token.start().to_usize(),
        )
}

struct Collector<'a, F> {
    source: &'a str,
    parents: Vec<&'a str>,
    function: F,
}

impl<'a, F: FnMut(&'a ast::StmtFunctionDef, String)> Visitor<'a> for Collector<'a, F> {
    fn visit_stmt(&mut self, stmt: &'a ast::Stmt) {
        match stmt {
            ast::Stmt::FunctionDef(function) => {
                self.parents.push(&self.source[function.name.range()]);
                (self.function)(function, self.parents.join("."));
                self.visit_body(&function.body);
                self.parents.pop();
            }
            ast::Stmt::ClassDef(class) => {
                self.parents.push(&self.source[class.name.range()]);
                self.visit_body(&class.body);
                self.parents.pop();
            }
            _ => visitor::walk_stmt(self, stmt),
        }
    }
}

#[cfg(test)]
mod tests;
