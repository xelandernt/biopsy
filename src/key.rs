//! Exact, in-memory encoding of a scope-normalized Ruff AST.
//!
//! The root type is known. Each record has fixed, typed field slots, each sum
//! has a variant tag, and variable-size fields and options are framed. Thus
//! the bytes themselves define equality; they are not a digest or a stable
//! persistence format. Source positions are only used to recover observable
//! data or relative order not stored directly in the AST.
//!
//! The optional similarity stream records syntax variants and field values as
//! atomic tokens. Empty lists, absent options, and false flags are retained
//! only in the exact encoding to avoid inflating scores with empty metadata.
//! Populated field slots distinguish constructs such as the lower and upper
//! bounds of a slice.

mod literals;
mod schema;

use std::collections::HashMap;

use ruff_python_ast::{ArgOrKeyword, Arguments, Expr, Identifier, StmtFunctionDef, name::Name};

use crate::similarity::{TokenInterner, TokenKind};

/// Encode a normalized candidate, ignoring its own declared name. `source`
/// must be the original parser input, and normalization must retain ranges.
pub(super) fn encode_function(
    function: &StmtFunctionDef,
    source: &str,
    interner: Option<&mut TokenInterner>,
) -> (Box<[u8]>, Vec<usize>) {
    let mut out = Encoder {
        bytes: Vec::new(),
        source,
        expression_mode: ExpressionMode::Value,
        interner,
        tokens: Vec::new(),
        binding_positions: HashMap::new(),
        binding_position: 0,
    };
    out.function(function, false);
    (out.bytes.into_boxed_slice(), out.tokens)
}

#[cfg(test)]
pub(super) fn function_key(function: &StmtFunctionDef, source: &str) -> Box<[u8]> {
    encode_function(function, source, None).0
}

struct Encoder<'a> {
    bytes: Vec<u8>,
    source: &'a str,
    expression_mode: ExpressionMode,
    interner: Option<&'a mut TokenInterner>,
    tokens: Vec<usize>,
    binding_positions: HashMap<String, usize>,
    binding_position: usize,
}

enum ExpressionMode {
    Value,
    StringizedAnnotation,
}

trait WriteKey {
    fn write(&self, out: &mut Encoder<'_>);

    fn write_field(&self, out: &mut Encoder<'_>, _field: &'static str) {
        self.write(out);
    }
}

impl Encoder<'_> {
    fn tag(&mut self, value: u8) {
        self.tag_with_kind(TokenKind::Marker, value);
    }

    fn variant<T>(&mut self, value: u8) {
        self.tag_with_kind(TokenKind::Variant(std::any::type_name::<T>()), value);
    }

    fn tag_with_kind(&mut self, kind: TokenKind, value: u8) {
        let start = self.bytes.len();
        self.bytes.push(value);
        self.token(kind, start);
    }

    fn token(&mut self, kind: TokenKind, start: usize) {
        if let Some(interner) = self.interner.as_deref_mut() {
            self.tokens
                .push(interner.intern(kind, &self.bytes[start..]));
        }
    }

    fn write_len(&mut self, mut len: usize) {
        // Unsigned base-128, in its shortest form.
        while len >= 128 {
            self.bytes.push((len as u8 & 127) | 128);
            len >>= 7;
        }
        self.bytes.push(len as u8);
    }

    fn len(&mut self, len: usize) {
        self.field_len(len, TokenKind::Length);
    }

    fn field_len(&mut self, len: usize, kind: TokenKind) {
        let start = self.bytes.len();
        self.write_len(len);
        if len != 0 {
            self.token(kind, start);
        }
    }

    fn data(&mut self, value: &[u8]) {
        let start = self.write_data(value);
        self.token(TokenKind::Data, start);
    }

    fn write_data(&mut self, value: &[u8]) -> usize {
        self.write_len(value.len());
        let start = self.bytes.len();
        self.bytes.extend_from_slice(value);
        start
    }

    fn identifier(&mut self, name: &str) {
        if self.interner.is_none() {
            self.write_data(name.as_bytes());
            return;
        }
        let kind = if name.starts_with("\0local:") {
            TokenKind::Local
        } else if name.starts_with("\0type-parameter:") {
            TokenKind::TypeParameter
        } else {
            self.data(name.as_bytes());
            return;
        };
        self.write_data(name.as_bytes());
        if let Some(interner) = self.interner.as_deref_mut() {
            // Encode the previous use of this binding in the identifier stream.
            // An inserted binding can shift declaration IDs without changing
            // the distances between existing uses.
            self.binding_position += 1;
            let position = self.binding_position;
            let previous = match self.binding_positions.get_mut(name) {
                Some(previous) => Some(std::mem::replace(previous, position)),
                None => {
                    self.binding_positions.insert(name.to_owned(), position);
                    None
                }
            };
            let distance = previous.map_or(0, |previous| position - previous);
            self.tokens
                .push(interner.intern(kind, &distance.to_le_bytes()));
        }
    }

    fn number(&mut self, value: &[u8]) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(value);
        self.token(TokenKind::Number, start);
    }

    fn list<T: WriteKey>(&mut self, values: &[T]) {
        self.field_list(values, TokenKind::Length);
    }

    fn field_list<T: WriteKey>(&mut self, values: &[T], kind: TokenKind) {
        self.field_len(values.len(), kind);
        for value in values {
            value.write(self);
        }
    }

    fn write_stringized_annotation(&mut self, expression: &Expr) {
        let previous = std::mem::replace(
            &mut self.expression_mode,
            ExpressionMode::StringizedAnnotation,
        );
        expression.write(self);
        self.expression_mode = previous;
    }

    fn function(&mut self, function: &StmtFunctionDef, nested: bool) {
        let StmtFunctionDef {
            node_index: _,
            range: _,
            is_async,
            decorator_list,
            name,
            type_params,
            parameters,
            returns,
            body,
        } = function;
        is_async.write(self);
        self.field_list(decorator_list, TokenKind::List("decorator_list"));
        if nested {
            name.write(self);
        }
        type_params.write_field(self, "type_params");
        parameters.write(self);
        returns.write_field(self, "returns");
        self.field_list(body, TokenKind::List("body"));
    }
}

impl WriteKey for StmtFunctionDef {
    fn write(&self, out: &mut Encoder<'_>) {
        out.function(self, true);
    }
}

impl WriteKey for Arguments {
    fn write(&self, out: &mut Encoder<'_>) {
        let Self {
            range: _,
            node_index: _,
            args,
            keywords,
        } = self;
        // Ruff splits these into two lists, but the key also retains their
        // interleaving (e.g. `call(k=1, *a)` vs `call(*a, k=1)`).
        out.len(args.len() + keywords.len());
        for argument in self.iter_source_order() {
            match argument {
                ArgOrKeyword::Arg(value) => {
                    out.tag(0);
                    value.write(out);
                }
                ArgOrKeyword::Keyword(value) => {
                    out.tag(1);
                    value.write(out);
                }
            }
        }
    }
}

impl<T: WriteKey + ?Sized> WriteKey for Box<T> {
    fn write(&self, out: &mut Encoder<'_>) {
        self.as_ref().write(out);
    }
}

impl<T: WriteKey> WriteKey for Option<T> {
    fn write(&self, out: &mut Encoder<'_>) {
        out.bytes.push(u8::from(self.is_some()));
        if let Some(value) = self {
            value.write(out);
        }
    }

    fn write_field(&self, out: &mut Encoder<'_>, field: &'static str) {
        if self.is_some()
            && let Some(interner) = out.interner.as_deref_mut()
        {
            out.tokens
                .push(interner.intern(TokenKind::Option(field), &[]));
        }
        self.write(out);
    }
}

impl WriteKey for bool {
    fn write(&self, out: &mut Encoder<'_>) {
        if *self {
            out.tag(1);
        } else {
            out.bytes.push(0);
        }
    }
}

impl WriteKey for u32 {
    fn write(&self, out: &mut Encoder<'_>) {
        out.number(&self.to_le_bytes());
    }
}

impl WriteKey for str {
    fn write(&self, out: &mut Encoder<'_>) {
        out.data(self.as_bytes());
    }
}

impl WriteKey for Identifier {
    fn write(&self, out: &mut Encoder<'_>) {
        out.identifier(self.as_str());
    }
}

impl WriteKey for Name {
    fn write(&self, out: &mut Encoder<'_>) {
        out.identifier(self.as_str());
    }
}

#[cfg(test)]
mod tests;
