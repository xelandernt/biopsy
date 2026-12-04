use std::borrow::Cow;

use ruff_python_ast::{
    ExprBytesLiteral, ExprFString, ExprStringLiteral, ExprTString, FStringPart,
    InterpolatedElement, InterpolatedStringElement, Number, StringLiteral,
};
use ruff_text_size::Ranged;

use super::{Encoder, ExpressionMode, TokenKind, WriteKey};

impl WriteKey for Number {
    fn write(&self, out: &mut Encoder<'_>) {
        match self {
            Self::Int(value) => {
                out.tag(0);
                if let Some(value) = value.as_u64() {
                    out.tag(0);
                    out.number(&value.to_le_bytes());
                } else {
                    out.tag(1);
                    // Ruff exposes overflowing integers in token spelling via Display.
                    out.data(&large_integer(&value.to_string()));
                }
            }
            Self::Float(value) => {
                out.tag(1);
                out.number(&value.to_bits().to_le_bytes());
            }
            Self::Complex { real, imag } => {
                out.tag(2);
                out.number(&real.to_bits().to_le_bytes());
                out.number(&imag.to_bits().to_le_bytes());
            }
        }
    }
}

/// Canonical little-endian magnitude. A sign, if any, is a separate AST node.
fn large_integer(token: &str) -> Vec<u8> {
    let (radix, digits): (u32, _) = match token.as_bytes()[1] {
        b'b' | b'B' => (2, &token[2..]),
        b'o' | b'O' => (8, &token[2..]),
        b'x' | b'X' => (16, &token[2..]),
        _ => (10, token),
    };
    let mut bytes = Vec::new();
    if radix == 10 {
        let digits = digits.replace('_', "");
        let mut limbs = Vec::<u32>::new();
        for chunk in digits.as_bytes().rchunks(9).rev() {
            let base = 10u64.pow(chunk.len() as u32);
            let mut carry = chunk.iter().fold(0u64, |n, d| n * 10 + u64::from(d - b'0'));
            for limb in &mut limbs {
                carry += u64::from(*limb) * base;
                *limb = carry as u32;
                carry >>= 32;
            }
            if carry != 0 {
                limbs.push(carry as u32);
            }
        }
        for limb in limbs {
            bytes.extend_from_slice(&limb.to_le_bytes());
        }
    } else {
        let width = radix.trailing_zeros();
        let (mut pending, mut bits) = (0u32, 0);
        for digit in digits.chars().rev().filter(|&digit| digit != '_') {
            pending |= digit.to_digit(radix).expect("parsed digit") << bits;
            bits += width;
            if bits >= 8 {
                bytes.push(pending as u8);
                pending >>= 8;
                bits -= 8;
            }
        }
        if bits != 0 {
            bytes.push(pending as u8);
        }
    }
    while bytes.last() == Some(&0) {
        bytes.pop();
    }
    bytes
}

impl WriteKey for ExprBytesLiteral {
    fn write(&self, out: &mut Encoder<'_>) {
        out.write_len(self.value.len());
        let start = out.bytes.len();
        out.bytes.extend(self.value.bytes());
        out.token(TokenKind::Data, start);
    }
}

impl WriteKey for ExprStringLiteral {
    fn write(&self, out: &mut Encoder<'_>) {
        let parts = self.value.as_slice();
        if matches!(out.expression_mode, ExpressionMode::StringizedAnnotation) {
            // CPython unparses a string constant with a `u` only when its
            // first token starts with lowercase `u`. This is independent of
            // the decoded value and ignores all later concatenated prefixes.
            parts
                .first()
                .is_some_and(|part| out.source[part.range].starts_with('u'))
                .write(out);
        }
        if let [part] = parts
            && !part.as_str().contains('\u{fffd}')
        {
            part.as_str().write(out);
            return;
        }
        let mut value = Vec::new();
        for part in self.value.iter() {
            literal_part(part, out.source, &mut value);
        }
        out.data(&value);
    }
}

fn literal_part(part: &StringLiteral, source: &str, data: &mut Vec<u8>) {
    decoded_text(
        part.as_str(),
        &source[part.range],
        part.flags.prefix().is_raw(),
        data,
    );
}

/// Ruff maps `\uD800`..`\uDFFF` to U+FFFD. Disambiguate only the affected
/// scalar positions using the source, preserving the decoded values everywhere
/// else. Surrogates use their three-byte WTF-8 representation in this key.
fn decoded_text(decoded: &str, spelling: &str, raw: bool, data: &mut Vec<u8>) {
    if raw || !decoded.contains('\u{fffd}') || !spelling.contains('\\') {
        data.extend_from_slice(decoded.as_bytes());
        return;
    }

    let mut originals = replacement_codepoints(spelling);
    let mut start = 0;
    for (offset, _) in decoded.match_indices('\u{fffd}') {
        data.extend_from_slice(&decoded.as_bytes()[start..offset]);
        let code = originals.next().unwrap_or(0xfffd);
        data.extend_from_slice(&[
            0xe0 | (code >> 12) as u8,
            0x80 | ((code >> 6) & 63) as u8,
            0x80 | (code & 63) as u8,
        ]);
        start = offset + '\u{fffd}'.len_utf8();
    }
    data.extend_from_slice(&decoded.as_bytes()[start..]);
}

fn replacement_codepoints(mut src: &str) -> impl Iterator<Item = u32> + '_ {
    std::iter::from_fn(move || {
        while let Some(index) = src.find(['\\', '\u{fffd}']) {
            src = &src[index..];
            if let Some(rest) = src.strip_prefix('\u{fffd}') {
                src = rest;
                return Some(0xfffd);
            }
            src = &src[1..];
            let next = src.chars().next()?;
            src = &src[next.len_utf8()..];
            let width = match next {
                'u' => 4,
                'U' => 8,
                'N' => {
                    if let Some((name, rest)) =
                        src.strip_prefix('{').and_then(|s| s.split_once('}'))
                    {
                        src = rest;
                        if name.eq_ignore_ascii_case("REPLACEMENT CHARACTER") {
                            return Some(0xfffd);
                        }
                    }
                    continue;
                }
                '\u{fffd}' => return Some(0xfffd),
                _ => continue,
            };
            if let Some(code) = src
                .get(..width)
                .and_then(|hex| u32::from_str_radix(hex, 16).ok())
            {
                src = &src[width..];
                if matches!(code, 0xd800..=0xdfff | 0xfffd) {
                    return Some(code);
                }
            }
        }
        None
    })
}

impl WriteKey for ExprFString {
    fn write(&self, out: &mut Encoder<'_>) {
        let mut segments = Segments::default();
        for part in self.value.iter() {
            match part {
                FStringPart::Literal(literal) => {
                    literal_part(literal, out.source, &mut segments.pending);
                }
                FStringPart::FString(part) => {
                    segments.push(&part.elements, part.flags.prefix().is_raw(), out.source);
                }
            }
        }
        segments.write(out, false);
    }
}

impl WriteKey for ExprTString {
    fn write(&self, out: &mut Encoder<'_>) {
        let mut segments = Segments::default();
        for part in self.value.iter() {
            segments.push(&part.elements, part.flags.prefix().is_raw(), out.source);
        }
        segments.write(out, true);
    }
}

#[derive(Default)]
struct Segments<'a> {
    pending: Vec<u8>,
    items: Vec<Segment<'a>>,
}

enum Segment<'a> {
    Literal(Vec<u8>),
    Interpolation(&'a InterpolatedElement, bool),
}

impl<'a> Segments<'a> {
    fn push(&mut self, elements: &'a [InterpolatedStringElement], raw: bool, source: &str) {
        for element in elements {
            match element {
                InterpolatedStringElement::Literal(literal) => {
                    decoded_text(
                        &literal.value,
                        &source[literal.range],
                        raw,
                        &mut self.pending,
                    );
                }
                InterpolatedStringElement::Interpolation(interpolation) => {
                    self.flush();
                    self.items.push(Segment::Interpolation(interpolation, raw));
                }
            }
        }
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            self.items
                .push(Segment::Literal(std::mem::take(&mut self.pending)));
        }
    }

    fn write(mut self, out: &mut Encoder<'_>, template: bool) {
        self.flush();
        out.len(self.items.len());
        for segment in self.items {
            match segment {
                Segment::Literal(value) => {
                    out.tag(0);
                    out.data(&value);
                }
                Segment::Interpolation(interpolation, raw) => {
                    out.tag(1);
                    write_interpolation(interpolation, raw, template, out);
                }
            }
        }
    }
}

fn write_interpolation(
    interpolation: &InterpolatedElement,
    raw: bool,
    template: bool,
    out: &mut Encoder<'_>,
) {
    let InterpolatedElement {
        range: _,
        node_index: _,
        expression,
        debug_text,
        conversion,
        format_spec,
    } = interpolation;
    expression.write(out);
    if let Some(debug) = debug_text {
        out.tag(1);
        observable_text(debug.as_str()).as_ref().write(out);
    } else {
        out.tag(0);
    }
    if template {
        let text = observable_text(template_expression(interpolation, out.source));
        text.trim_end().write(out);
    }
    conversion.write(out);
    if let Some(spec) = format_spec {
        out.tag(1);
        let mut segments = Segments::default();
        // A t-string's format specification is an evaluated f-string, not
        // another template. Only debug replacements in it expose source text.
        segments.push(&spec.elements, raw, out.source);
        segments.write(out, false);
    } else {
        out.tag(0);
    }
}

fn template_expression<'a>(interpolation: &InterpolatedElement, source: &'a str) -> &'a str {
    let end = interpolation.expression.end().to_usize();
    let mut tail = &source[end..interpolation.range.end().to_usize()];
    // Ruff's expression range can omit grouping parentheses. After the AST
    // expression, only closing parentheses and trivia may precede the field's
    // delimiter. Retain the former and let observable_text handle comments.
    loop {
        let rest = tail.trim_start_matches([' ', '\t', '\r', '\n', '\x0c', ')']);
        if let Some(comment) = rest.strip_prefix('#') {
            tail = comment.trim_start_matches(|c| !matches!(c, '\r' | '\n'));
        } else if let Some(rest) = rest
            .strip_prefix("\\\r\n")
            .or_else(|| rest.strip_prefix("\\\n"))
            .or_else(|| rest.strip_prefix("\\\r"))
        {
            tail = rest;
        } else {
            tail = rest;
            break;
        }
    }
    let start = interpolation.range.start().to_usize() + 1; // opening `{`
    let end = interpolation.range.end().to_usize() - tail.len();
    debug_assert!(matches!(
        tail.as_bytes().first(),
        Some(b'}' | b':' | b'!' | b'=')
    ));
    &source[start..end]
}

/// CPython's replacement-field metadata strips comments outside quoted text;
/// normalize physical newlines before applying the same quote/escape rules.
fn observable_text(source: &str) -> Cow<'_, str> {
    let source = if source.contains('\r') {
        Cow::Owned(source.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Cow::Borrowed(source)
    };
    if !source.contains('#') {
        return source;
    }
    let mut result = String::new();
    let mut quote = None;
    let mut chars = source.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                result.push(ch);
                result.extend(chars.next());
            }
            '\'' | '"' => {
                if quote == Some(ch) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(ch);
                }
                result.push(ch);
            }
            '#' if quote.is_none() => result.extend(chars.by_ref().find(|&c| c == '\n')),
            _ => result.push(ch),
        }
    }
    Cow::Owned(result)
}
