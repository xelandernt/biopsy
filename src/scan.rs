//! File parsing, candidate discovery, and collision-safe grouping.

use std::borrow::Cow;
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use ruff_python_ast::helpers::is_docstring_stmt;
use ruff_python_ast::token::{Token, TokenKind};
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, PythonVersion};
use ruff_python_parser::lexer::lex;
use ruff_python_parser::{Mode, ParseOptions, parse_unchecked};
use ruff_text_size::Ranged;

use crate::{
    complexity, exception_fallback, key, loop_io, module_size, protocols,
    scope::ScopeIndex,
    similarity::{self, TokenInterner},
};

pub(super) type Diagnostic = (usize, String);
pub(super) type ReviewFinding = ((String, usize), String, (String, usize));

#[derive(Clone, Copy)]
pub(super) enum ReviewCheck {
    ExceptionFallback,
    LoopIo,
}

pub(super) type Occurrence = (Arc<str>, usize, String);
pub(super) struct SimilarityGroup {
    pub(super) score: u16,
    pub(super) statements: usize,
    pub(super) occurrences: Vec<Occurrence>,
}

pub(super) struct ScanChecks {
    pub(super) similarity: bool,
    pub(super) module_size: bool,
    pub(super) complexity: bool,
}

#[derive(Default)]
pub(super) struct FileResult {
    pub(super) diagnostics: Vec<Diagnostic>,
    pub(super) module_lines: Option<usize>,
    pub(super) complexities: Vec<(usize, String, usize)>,
}

impl FileResult {
    fn with_diagnostics(diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            diagnostics,
            ..Self::default()
        }
    }
}

struct Candidate {
    occurrences: Vec<Occurrence>,
    tokens: Option<Arc<[usize]>>,
    statements: usize,
}

pub(super) struct Scanner<S = RandomState> {
    by_key: HashMap<Box<[u8]>, Candidate, S>,
    interner: Option<TokenInterner>,
    indexed_modules: Vec<protocols::Module>,
    review: Option<ReviewCheck>,
    review_findings: Vec<ReviewFinding>,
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
            indexed_modules: Vec::new(),
            review: None,
            review_findings: Vec::new(),
        }
    }
}

impl<S: BuildHasher> Scanner<S> {
    pub(super) fn add_file(&mut self, path: &str, source: &str) -> Vec<Diagnostic> {
        self.check_file(
            path,
            source,
            ScanChecks {
                similarity: true,
                module_size: false,
                complexity: false,
            },
            None,
        )
        .diagnostics
    }

    pub(super) fn with_review(mut self, review: Option<ReviewCheck>) -> Self {
        self.review = review;
        self
    }

    pub(super) fn check_file(
        &mut self,
        path: &str,
        source: &str,
        checks: ScanChecks,
        protocol_module: Option<(&str, bool)>,
    ) -> FileResult {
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
            return FileResult::with_diagnostics(vec![(line, "source contains a NUL byte".into())]);
        }
        if u32::try_from(source.len()).is_err() {
            return FileResult::with_diagnostics(vec![(1, "source is too large to parse".into())]);
        }
        let source = if source.contains('\r') {
            Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n"))
        } else {
            Cow::Borrowed(source)
        };
        if exceeds_nesting_budget(&source) {
            // Ruff 0.0.10's public lexer exposes kinds but not ranges. Newline
            // tokens alone miss line breaks inside strings and explicit joins.
            return FileResult::with_diagnostics(vec![(
                1,
                "source exceeds the scanner's nesting budget".into(),
            )]);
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
            return FileResult::with_diagnostics(diagnostics);
        }
        let Some(parsed) = parsed.try_into_module() else {
            return FileResult::with_diagnostics(vec![(1, "expected a Python module".into())]);
        };
        let body = &parsed.syntax().body;
        let module_lines = checks
            .module_size
            .then(|| module_size::count(&source, body, parsed.tokens()));
        let mut complexities = Vec::new();
        if checks.similarity || checks.complexity {
            let similarity = checks
                .similarity
                .then(|| (ScopeIndex::new(body), Arc::<str>::from(path)));
            let mut collector = Collector {
                source: &source,
                parents: Vec::new(),
                function: |definition: &ast::StmtFunctionDef, qualified: String| {
                    let definition_line = line(def_offset(definition, parsed.tokens()));
                    if checks.complexity {
                        complexities.push((
                            definition_line,
                            qualified.clone(),
                            complexity::score(&definition.body),
                        ));
                    }
                    let Some((scope, path)) = &similarity else {
                        return;
                    };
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
                                    statements: StatementCount::count(&definition.body),
                                })
                                .occurrences
                                .push((Arc::clone(path), definition_line, qualified));
                        }
                        Err(error) => diagnostics.push((line(error.offset), error.message)),
                    }
                },
            };
            collector.visit_body(body);
        }
        if matches!(self.review, Some(ReviewCheck::ExceptionFallback)) {
            self.review_findings.extend(
                exception_fallback::findings(body, &source).into_iter().map(
                    |(primary, message, related)| {
                        (
                            (path.to_owned(), line(primary)),
                            message,
                            (path.to_owned(), line(related)),
                        )
                    },
                ),
            );
        }
        if let Some((name, is_package)) = protocol_module {
            self.indexed_modules.push(protocols::Module {
                path: path.to_owned(),
                name: name.to_owned(),
                is_package,
                newlines,
                syntax: parsed.into_syntax(),
            });
        }
        diagnostics.sort_unstable();
        diagnostics.dedup();
        FileResult {
            diagnostics,
            module_lines,
            complexities,
        }
    }

    pub(super) fn review_findings(&self) -> Vec<ReviewFinding> {
        let mut findings = self.review_findings.clone();
        if matches!(self.review, Some(ReviewCheck::LoopIo)) {
            findings.extend(loop_io::findings(&self.indexed_modules));
        }
        findings.sort_unstable();
        findings.dedup();
        findings
    }

    pub(super) fn protocol_findings(
        &self,
        structural: bool,
        stdlib: protocols::Stdlib,
    ) -> Vec<protocols::Finding> {
        protocols::findings(&self.indexed_modules, structural, stdlib)
    }

    pub(super) fn similarity_groups<E>(
        &self,
        threshold: u8,
        algorithm: similarity::Algorithm,
        check_interrupt: impl Fn() -> Result<(), E>,
    ) -> Result<Vec<SimilarityGroup>, E> {
        if self.interner.is_none() {
            return Ok(self
                .by_key
                .values()
                .filter(|candidate| candidate.occurrences.len() > 1)
                .map(|candidate| SimilarityGroup {
                    score: 10_000,
                    statements: candidate.statements,
                    occurrences: candidate.occurrences.clone(),
                })
                .collect());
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
        let (mut locations, profiles): (Vec<_>, _) = candidates
            .into_iter()
            .map(|(_, _, candidate, tokens)| {
                (
                    (candidate.statements, candidate.occurrences.clone()),
                    similarity::Profile::new(Arc::clone(tokens), threshold),
                )
            })
            .unzip();
        let mut groups: Vec<_> = similarity::Search::new(profiles)
            .groups(algorithm, check_interrupt)?
            .into_iter()
            .map(|(score, members)| {
                let mut statements = usize::MAX;
                let mut occurrences = Vec::new();
                for id in members {
                    let (count, locations) = &mut locations[id];
                    statements = statements.min(*count);
                    occurrences.append(locations);
                }
                SimilarityGroup {
                    score,
                    statements,
                    occurrences,
                }
            })
            .collect();
        groups.extend(
            locations
                .into_iter()
                .filter(|(_, group)| group.len() > 1)
                .map(|(statements, occurrences)| SimilarityGroup {
                    score: 10_000,
                    statements,
                    occurrences,
                }),
        );
        Ok(groups)
    }
}

/// Apply a conservative structural budget *before* Ruff builds an AST. Its
/// parser can build deep trees iteratively (e.g. `a + b + c + ...`), but even
/// rejecting such a tree after parsing would recursively drop it. Ruff can
/// also discard subtrees during error recovery, before handing us the AST.
pub(super) fn exceeds_nesting_budget(source: &str) -> bool {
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

#[derive(Default)]
struct StatementCount(usize);

impl StatementCount {
    fn count(body: &[ast::Stmt]) -> usize {
        let mut count = Self::default();
        count.visit_body(body);
        count.0
    }
}

impl<'a> Visitor<'a> for StatementCount {
    fn visit_stmt(&mut self, stmt: &'a ast::Stmt) {
        if matches!(stmt, ast::Stmt::ClassDef(_) | ast::Stmt::FunctionDef(_))
            || is_docstring_stmt(stmt)
        {
            return;
        }
        self.0 += 1;
        visitor::walk_stmt(self, stmt);
    }

    fn visit_expr(&mut self, _expr: &'a ast::Expr) {}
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
