//! Parsing that only returns trees shallow enough to process recursively.

use ruff_python_ast::token::TokenKind;
use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, TraversalSignal};
use ruff_python_ast::{AnyNodeRef, Mod};
use ruff_python_parser::lexer::lex;
use ruff_python_parser::{Mode, ParseOptions, Parsed, parse_unchecked};

/// The scanner's visitors, and the code that drops a tree, recurse once or
/// more for each level.
const MAX_DEPTH: usize = 256;

/// Parse `source`, or return `None` if its syntax tree has more than
/// [`MAX_DEPTH`] levels or its tokens suggest that it would have far more.
pub(super) fn parse(source: &str, options: ParseOptions) -> Option<Parsed<Mod>> {
    if has_runaway_chain(source) {
        return None;
    }
    let parsed = parse_unchecked(source, options);
    let mut depth = Depth::default();
    depth.visit_mod(parsed.syntax());
    if depth.exceeded {
        // Dropping the tree would recurse through all of its levels.
        std::mem::forget(parsed);
        return None;
    }
    Some(parsed)
}

#[derive(Default)]
struct Depth {
    current: usize,
    exceeded: bool,
}

impl<'a> SourceOrderVisitor<'a> for Depth {
    fn enter_node(&mut self, _: AnyNodeRef<'a>) -> TraversalSignal {
        self.current += 1;
        self.exceeded |= self.current > MAX_DEPTH;
        if self.exceeded {
            TraversalSignal::Skip
        } else {
            TraversalSignal::Traverse
        }
    }

    fn leave_node(&mut self, _: AnyNodeRef<'a>) {
        self.current -= 1;
    }
}

/// Estimate the nesting from tokens, before Ruff builds a tree.
///
/// [`Depth`] comes too late for some source. Ruff's parser recurses through
/// lambda defaults without growing its stack. It can also discard a deep
/// subtree while it recovers from a syntax error, which drops it recursively.
fn has_runaway_chain(source: &str) -> bool {
    const MAX_CHAIN: usize = 2 * MAX_DEPTH;
    let mut lexer = lex(source, Mode::Module);
    let mut chain = 0;
    // The chain length at each open bracket. Its elements all start there, and
    // code after the closing bracket continues from there.
    let mut open: Vec<usize> = Vec::new();
    loop {
        match lexer.next_token() {
            TokenKind::EndOfFile => return false,
            TokenKind::Newline => {
                chain = 0;
                open.clear();
            }
            TokenKind::Lpar
            | TokenKind::Lsqb
            | TokenKind::Lbrace
            | TokenKind::FStringStart
            | TokenKind::TStringStart => {
                chain += 1;
                open.push(chain);
            }
            TokenKind::Rpar
            | TokenKind::Rsqb
            | TokenKind::Rbrace
            | TokenKind::FStringEnd
            | TokenKind::TStringEnd => chain = open.pop().unwrap_or(chain),
            TokenKind::Comma => chain = open.last().copied().unwrap_or(chain),
            // The next commas can separate parameters or yielded values. Those
            // are part of this element and add a level of their own.
            TokenKind::Lambda | TokenKind::Yield => {
                chain += 2;
                if let Some(start) = open.last_mut() {
                    *start = chain;
                }
            }
            // Leaves and separators do not extend a chain. A colon separates
            // fields of a construct whose opener or keyword already counts.
            TokenKind::Name
            | TokenKind::Int
            | TokenKind::Float
            | TokenKind::Complex
            | TokenKind::String
            | TokenKind::FStringMiddle
            | TokenKind::TStringMiddle
            | TokenKind::None
            | TokenKind::True
            | TokenKind::False
            | TokenKind::Ellipsis
            | TokenKind::Colon
            | TokenKind::Equal
            | TokenKind::Comment
            | TokenKind::NonLogicalNewline => (),
            _ => chain += 1,
        }
        if chain > MAX_CHAIN {
            return true;
        }
    }
}
