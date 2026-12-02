//! Exact, in-memory encoding of a scope-normalized Ruff AST.
//!
//! The root type is known. Each record has fixed, typed field slots, each sum
//! has a variant tag, and variable-size fields and options are framed. Thus
//! the bytes themselves define equality; they are not a digest or a stable
//! persistence format. Source positions are only used to recover observable
//! data or relative order not stored directly in the AST.

mod literals;
mod schema;

use ruff_python_ast::{ArgOrKeyword, Arguments, Expr, Identifier, StmtFunctionDef, name::Name};

/// Encode a normalized candidate, ignoring its own declared name. `source`
/// must be the original parser input, and normalization must retain ranges.
pub(super) fn function_key(function: &StmtFunctionDef, source: &str) -> Box<[u8]> {
    let mut out = Encoder {
        bytes: Vec::new(),
        source,
        expression_mode: ExpressionMode::Value,
    };
    out.function(function, false);
    out.bytes.into_boxed_slice()
}

struct Encoder<'a> {
    bytes: Vec<u8>,
    source: &'a str,
    expression_mode: ExpressionMode,
}

enum ExpressionMode {
    Value,
    StringizedAnnotation,
}

trait WriteKey {
    fn write(&self, out: &mut Encoder<'_>);
}

impl Encoder<'_> {
    fn tag(&mut self, value: u8) {
        self.bytes.push(value);
    }

    fn len(&mut self, mut len: usize) {
        // Unsigned base-128, in its shortest form.
        while len >= 128 {
            self.tag((len as u8 & 127) | 128);
            len >>= 7;
        }
        self.tag(len as u8);
    }

    fn data(&mut self, value: &[u8]) {
        self.len(value.len());
        self.bytes.extend_from_slice(value);
    }

    fn list<T: WriteKey>(&mut self, values: &[T]) {
        self.len(values.len());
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
        self.list(decorator_list);
        if nested {
            name.write(self);
        }
        type_params.write(self);
        parameters.write(self);
        returns.write(self);
        self.list(body);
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
        match self {
            None => out.tag(0),
            Some(value) => {
                out.tag(1);
                value.write(out);
            }
        }
    }
}

impl WriteKey for bool {
    fn write(&self, out: &mut Encoder<'_>) {
        out.tag(u8::from(*self));
    }
}

impl WriteKey for u32 {
    fn write(&self, out: &mut Encoder<'_>) {
        out.bytes.extend_from_slice(&self.to_le_bytes());
    }
}

impl WriteKey for str {
    fn write(&self, out: &mut Encoder<'_>) {
        out.data(self.as_bytes());
    }
}

impl WriteKey for Identifier {
    fn write(&self, out: &mut Encoder<'_>) {
        self.as_str().write(out);
    }
}

impl WriteKey for Name {
    fn write(&self, out: &mut Encoder<'_>) {
        self.as_str().write(out);
    }
}

#[cfg(test)]
mod tests;
