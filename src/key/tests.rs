use ruff_python_ast::Stmt;
use ruff_python_parser::parse_module;

use super::function_key;
use crate::scope::ScopeIndex;

fn key(source: &str) -> Box<[u8]> {
    let parsed = parse_module(source).unwrap();
    let [Stmt::FunctionDef(function)] = parsed.suite().as_slice() else {
        panic!("expected one function");
    };
    function_key(function, source)
}

fn normalized_key(source: &str) -> Box<[u8]> {
    let parsed = parse_module(source).unwrap();
    let body = parsed.suite();
    let mut function = body
        .iter()
        .find_map(Stmt::as_function_def_stmt)
        .unwrap()
        .clone();
    ScopeIndex::new(body).normalize(&mut function).unwrap();
    function_key(&function, source)
}

const FUTURE_ANNOTATIONS: &str = "from __future__ import annotations\n";

fn future_key(function: &str) -> Box<[u8]> {
    normalized_key(&format!("{FUTURE_ANNOTATIONS}{function}"))
}

fn returned(expression: &str) -> Box<[u8]> {
    key(&format!("def candidate(x):\n    return {expression}\n"))
}

#[test]
fn ignores_trivia_and_only_the_root_declared_name() {
    assert_eq!(
        key("def f(x): return (x,) # comment\n"),
        key("\n\ndef other(x):\n    return x,\n"),
    );
    assert_ne!(
        key("def f():\n    def inner(): pass\n"),
        key("def f():\n    def renamed(): pass\n"),
    );
    assert_ne!(key("def f(): return f()"), key("def g(): return g()"));
}

#[test]
fn frames_option_slots_lists_and_variable_fields() {
    assert_ne!(returned("x[:1]"), returned("x[1:]"));
    assert_ne!(returned("x[::1]"), returned("x[:1]"));
    assert_ne!(returned("('a', 'bc')"), returned("('ab', 'c')"));
    assert_ne!(returned("((1, 2), 3)"), returned("(1, (2, 3))"));
    assert_ne!(returned("[(1,)]"), returned("([1],)"));
    assert_ne!(returned("call(a=1, *x)"), returned("call(*x, a=1)"));
    assert_ne!(returned("call(label=x)"), returned("call(other=x)"));
    assert_ne!(returned("x.total"), returned("x.price"));
    assert_ne!(returned("x + 1"), returned("x - 1"));
}

#[test]
fn keeps_function_headers_and_statement_kinds() {
    for (a, b) in [
        ("def f(x=1): pass", "def f(x=2): pass"),
        ("def f(x, /): pass", "def f(x): pass"),
        ("def f(*, x): pass", "def f(x): pass"),
        ("def f(*x): pass", "def f(**x): pass"),
        ("def f(x: list): pass", "def f(x: set): pass"),
        ("def f() -> list: pass", "def f(): pass"),
        ("@decorate\ndef f(): pass", "def f(): pass"),
        ("async def f(): pass", "def f(): pass"),
        ("def f(): 'doc'; pass", "def f(): pass"),
        ("def f(): a(); b()", "def f(): b(); a()"),
        ("def f(): x: T", "def f(): (x): T"),
    ] {
        assert_ne!(key(a), key(b), "{a} vs {b}");
    }
}

#[test]
fn expression_context_is_part_of_the_key() {
    let source = "def f(): return x";
    let parsed = parse_module(source).unwrap();
    let mut function = parsed.suite()[0].as_function_def_stmt().unwrap().clone();
    let before = function_key(&function, source);
    let Stmt::Return(stmt) = &mut function.body[0] else {
        panic!()
    };
    let ruff_python_ast::Expr::Name(name) = stmt.value.as_deref_mut().unwrap() else {
        panic!()
    };
    name.ctx = ruff_python_ast::ExprContext::Del;
    assert_ne!(before, function_key(&function, source));
}

#[test]
fn literals_encode_values_not_spellings_and_keep_types() {
    for (a, b) in [
        ("0x10", "16"),
        ("1.5e0", "1.50"),
        ("2j", "2.0J"),
        ("0x1_0000_0000_0000_0000", "18_446_744_073_709_551_616"),
        (
            "0o200_000_000_000_000_000_000_0",
            "18_446_744_073_709_551_616",
        ),
        ("'a' 'b'", "'ab'"),
        (r"b'\x61' b'b'", "b'ab'"),
        (r"'\uD800'", r"'\U0000D800'"),
        (r"f'\uD800{x}'", r"f'\U0000D800{x}'"),
        (r"'\N{replacement character}\ud800'", r"'�\ud800'"),
    ] {
        assert_eq!(returned(a), returned(b), "{a} vs {b}");
    }
    for (a, b) in [
        ("16", "16.0"),
        ("16", "'16'"),
        ("2.0", "2.0j"),
        ("1", "True"),
        ("b'ab'", "'ab'"),
        ("None", "..."),
        (r"'\uD800'", r"'\uD801'"),
        (r"'\uD800'", "'�'"),
        (r"f'\uD800{x}'", "f'�{x}'"),
        (r"'\uD800�'", r"'�\uD800'"),
    ] {
        assert_ne!(returned(a), returned(b), "{a} vs {b}");
    }
}

#[test]
fn unicode_prefix_matters_only_in_stringized_annotations() {
    let prefixed = "def f(x: u'T'): return x";
    let plain = "def g(y: 'T'): return y";
    assert_ne!(future_key(prefixed), future_key(plain));
    assert_eq!(normalized_key(prefixed), normalized_key(plain));
    assert_ne!(future_key(plain), normalized_key(plain));

    // Defaults and bodies remain ordinary expressions even after the encoder
    // has traversed a stringized parameter or return annotation.
    assert_eq!(
        future_key("def f(x: u'T' = u'D') -> u'R': return u'V', x"),
        future_key("def g(y: u'T' = 'D') -> u'R': return 'V', y"),
    );
    assert_ne!(
        future_key("def f() -> L[(u'T',)]: pass"),
        future_key("def g() -> L[('T',)]: pass"),
    );
}

#[test]
fn stringized_literals_use_cpython_constant_kind_and_decoded_value() {
    let annotation = |expr| future_key(&format!("def f(x: {expr}): return x"));
    for (a, b) in [
        ("u'Ty'", "(u\"T\" # still one constant\n 'y')"),
        ("u'T'", "u'' r'T'"),
        ("'Ty'", "'T' u'y'"),
        ("'T'", "U'T'"),
        ("'Ty'", "U'T' u'y'"),
        ("'T'", "r'' u'T'"),
        (r"r'\n'", r"R'\n'"),
        (r"r'\n'", r"'\\n'"),
        (r"u'\x54'", "u'T'"),
        ("u'a' f'b'", "f'ab'"),
    ] {
        assert_eq!(annotation(a), annotation(b), "{a} vs {b}");
    }
    for (a, b) in [
        ("u'T' 'y'", "'T' u'y'"),
        (r"r'\n'", r"'\n'"),
        (r#"f'{u"T"}'"#, r#"f'{U"T"}'"#),
    ] {
        assert_ne!(annotation(a), annotation(b), "{a} vs {b}");
    }
}

#[test]
fn preserves_debug_and_template_text_but_not_ordinary_formatting() {
    for (a, b) in [
        (r#"f"{ x + 1 }""#, "f'{x+1}'"),
        ("'hello ' f'{x}'", "f'hello {x}'"),
        ("t'hello ' t'{x} ' t'world'", "t'hello {x} world'"),
        ("t'{x:{ (x) }}'", "t'{x:{x}}'"),
        ("t'{x   }'", "t'{x}'"),
        ("t'''{(x #a\n )}'''", "t'''{(x #b\n )}'''"),
        ("f'''{(x #a\n ) =}'''", "f'''{(x #b\n ) =}'''"),
    ] {
        assert_eq!(returned(a), returned(b), "{a} vs {b}");
    }
    for (a, b) in [
        ("f'{x}'", "t'{x}'"),
        ("f'{x=}'", "f'{x =}'"),
        ("f'{x!s}'", "f'{x!r}'"),
        ("f'{x}'", "f'{x:}'"),
        ("t'{x+1}'", "t'{x + 1}'"),
        ("t'{x}'", "t'{ x}'"),
        ("t'{x}'", "t'{(x)}'"),
        ("t'''{(x) # colon: \n}'''", "t'{x}'"),
        (r#"t"{'# keep me'}""#, r#"t"{'# or me'}""#),
    ] {
        assert_ne!(returned(a), returned(b), "{a} vs {b}");
    }
}
