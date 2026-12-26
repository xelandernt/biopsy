use std::hash::{BuildHasherDefault, Hasher};

use super::{Occurrence, ReviewCheck, ScanChecks, Scanner};
use crate::{protocols::Stdlib, similarity::Algorithm};

fn exact_groups(scanner: &Scanner<impl std::hash::BuildHasher>) -> Vec<Vec<Occurrence>> {
    let mut groups: Vec<_> = scanner
        .similarity_groups(100, Algorithm::CompleteLinkage, || Ok::<_, ()>(()))
        .unwrap()
        .into_iter()
        .map(|group| group.occurrences)
        .collect();
    for group in &mut groups {
        group.sort_unstable();
    }
    groups.sort_unstable();
    groups
}

#[test]
fn rejects_deep_binary_chains_before_collecting_any_functions() {
    let mut scanner = Scanner::default();
    let shallow = "def copy():\n    return 42\n";
    assert!(scanner.add_file("shallow.py", shallow).is_empty());

    for terms in [10_000, 100_000] {
        let chain = format!("{}1", "1 +\n    ".repeat(terms - 1));
        let valid = format!("{shallow}def deep():\n    return ({chain})\n");
        // Ruff can discard the invalid keyword name during error recovery.
        let invalid = format!("{shallow}f({chain}=0)\n");
        for source in [valid, invalid] {
            let diagnostics = scanner.add_file("deep.py", &source);
            assert_eq!(diagnostics.len(), 1);
            assert!(diagnostics[0].1.contains("nesting budget"));
        }
    }
    assert!(exact_groups(&scanner).is_empty());
}

#[test]
fn rejects_deep_postfix_prefix_and_delimiter_nesting() {
    let mut scanner = Scanner::default();
    let depth = 1_000;
    for source in [
        format!("value{}\n", ".field()[0]".repeat(depth)),
        format!("{}None{}\n", "([{".repeat(depth), "}])".repeat(depth)),
        format!("{}None\n", "not ".repeat(depth)),
        // These commas separate parameters, not the nested lambdas.
        format!(
            "{}None{}\n",
            "lambda a=None, b=".repeat(depth),
            ": None".repeat(depth)
        ),
        // Brackets hide the commas' role from the token check.
        format!(
            "[{}None{}]\n",
            "lambda a=None, b=".repeat(depth),
            ": None".repeat(depth)
        ),
        // Each call wraps the one inside it in a chain of its own.
        format!(
            "{}None{}\n",
            "f(".repeat(100),
            format!("){}", ".field".repeat(100)).repeat(100)
        ),
    ] {
        let diagnostics = scanner.add_file("deep.py", &source);
        assert_eq!(diagnostics.len(), 1);
        assert!(diagnostics[0].1.contains("nesting budget"));
    }
}

#[test]
fn wide_flat_literals_do_not_hide_unrelated_duplicates() {
    let pairs = (0..300)
        .map(|key| format!("{key}: {key}"))
        .collect::<Vec<_>>()
        .join(", ");
    for literal in [
        format!("{{{pairs}}}"),
        format!("({}None)", "None, ".repeat(259)),
        format!("{}None", "None, ".repeat(259)),
        format!("[{}]", "True, False, ..., ".repeat(100)),
        format!("[{}]", "path('a/', views.a, name='a'), ".repeat(1_000)),
        format!("[{}]", "{'a': [1, -2], 'b': (c.d or e)}, ".repeat(1_000)),
        format!("({})", "f'{a.b}: {c[0]}' ".repeat(300)),
        format!("{}None", "name = ".repeat(1_000)),
    ] {
        let mut scanner = Scanner::default();
        let source = format!("{literal}\ndef first(): return 42\ndef second(): return 42\n");
        assert!(scanner.add_file("wide.py", &source).is_empty());
        assert_eq!(
            exact_groups(&scanner),
            [vec![
                ("wide.py".into(), 2, "first".into()),
                ("wide.py".into(), 3, "second".into()),
            ]]
        );
    }
}

#[test]
fn bounds_nested_suites_but_not_wide_literal_lists_or_long_files() {
    let mut scanner = Scanner::default();
    let mut nested = String::new();
    for depth in 0..300 {
        nested.push_str(&" ".repeat(depth));
        nested.push_str("if True:\n");
    }
    nested.push_str(&" ".repeat(300));
    nested.push_str("pass\n");
    let diagnostics = scanner.add_file("nested.py", &nested);
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].1.contains("nesting budget"));

    let wide = format!("[{}]\n{}", "1, ".repeat(10_000), "pass\n".repeat(10_000));
    assert!(scanner.add_file("wide.py", &wide).is_empty());
}

#[test]
fn rejects_deep_code_that_only_error_recovery_reaches() {
    // The lexer reads the rest of the file as one unclosed string. Ruff's
    // parser ends the f-string at those quotes and parses what follows.
    let source = format!("x = f\"\"\"{{\"\"\"\ny = 1{}\n", " + 1".repeat(200_000));
    let diagnostics = Scanner::default().add_file("hidden.py", &source);
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].1.contains("nesting budget"));
}

#[test]
fn every_check_handles_the_deepest_accepted_nesting() {
    // Tests run in threads with a 2 MiB stack. The main thread usually has more.
    let bodies: [fn(usize) -> String; 6] = [
        |depth| format!(" {}a{}", "f(".repeat(depth), ")".repeat(depth)),
        |depth| format!(" a{}", ".b".repeat(depth)),
        |depth| format!(" a{}", " + 1".repeat(depth)),
        |depth| format!(" {}a{}", "[b for b in ".repeat(depth), "]".repeat(depth)),
        |depth| format!(" {}a{}", "lambda b=".repeat(depth), ": b".repeat(depth)),
        |depth| {
            let mut body: String = (1..=depth)
                .map(|indent| format!("{}if a:\n", " ".repeat(indent)))
                .collect();
            body.push_str(&" ".repeat(depth + 1));
            body + "pass"
        },
    ];
    for body in bodies {
        let accepted = |depth, review| {
            let body = body(depth);
            let source = format!("def helper(a):\n{body}\nasync def example(a):\n{body}\n");
            let mut scanner = Scanner::new(true).with_review(review);
            let result = scanner.check_file(
                "nested.py",
                &source,
                ScanChecks {
                    similarity: true,
                    module_size: true,
                    complexity: true,
                },
                Some(("nested", false)),
            );
            scanner.review_findings();
            scanner.protocol_findings(true, Stdlib::All);
            result.diagnostics.is_empty()
        };
        let deepest = (1..=256).rev().find(|&depth| accepted(depth, None));
        for review in [
            ReviewCheck::ExceptionFallback,
            ReviewCheck::LoopIo,
            ReviewCheck::AsyncBlocking,
        ] {
            assert!(accepted(deepest.unwrap(), Some(review)));
        }
    }
}

#[test]
fn nul_rejects_the_whole_file_at_the_first_physical_offending_line() {
    let mut scanner = Scanner::default();
    let function = "def copy():\r\n    return 42\r";
    assert!(scanner.add_file("valid.py", function).is_empty());

    for (tail, expected_line) in [
        ("#\0\n#\0", 3),
        ("s = '''\ninside\0 a string'''", 4),
        ("\n# another line\r\0", 4),
    ] {
        let diagnostics = scanner.add_file("nul.py", &format!("{function}{tail}"));
        assert_eq!(
            diagnostics,
            [(expected_line, "source contains a NUL byte".into())]
        );
    }
    assert!(exact_groups(&scanner).is_empty());
}

#[test]
fn reports_raw_identifier_spans_in_qualified_names() {
    let mut scanner = Scanner::default();
    let source = "class Klass:\r\n    def ﬀactory(self):\r\n        @decorator\r\n        async def 𝑓oo():\r\n            return 42\r\n";
    assert!(scanner.add_file("unicode.py", source).is_empty());
    assert!(
        scanner
            .add_file("plain.py", "@decorator\nasync def copy():\n    return 42\n")
            .is_empty()
    );
    assert_eq!(
        exact_groups(&scanner),
        [vec![
            ("plain.py".into(), 2, "copy".into()),
            ("unicode.py".into(), 4, "Klass.ﬀactory.𝑓oo".into()),
        ]]
    );
}

#[test]
fn equal_hashes_do_not_merge_different_keys() {
    #[derive(Default)]
    struct ConstantHasher;

    impl Hasher for ConstantHasher {
        fn write(&mut self, _: &[u8]) {}

        fn finish(&self) -> u64 {
            0
        }
    }

    let mut scanner = Scanner {
        by_key: std::collections::HashMap::with_hasher(BuildHasherDefault::<ConstantHasher>::new()),
        interner: None,
        indexed_modules: Vec::new(),
        review: None,
        review_findings: Vec::new(),
    };
    let source = "def first(x):\n    return x + 1\ndef different(x):\n    return x + 2\ndef last(y):\n    return y + 1\n";
    assert!(scanner.add_file("collision.py", source).is_empty());
    assert_eq!(
        exact_groups(&scanner),
        [vec![
            ("collision.py".into(), 1, "first".into()),
            ("collision.py".into(), 5, "last".into()),
        ]]
    );
}
