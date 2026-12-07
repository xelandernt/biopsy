import os
import subprocess
import sys
from pathlib import Path

import pytest

from biopsy import _cli, _native


def _run(directory: Path, *args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, "-m", "biopsy._cli", *args],
        cwd=directory,
        capture_output=True,
        text=True,
        encoding="utf-8",
        env={**os.environ, "PYTHONIOENCODING": "utf-8", "PYTHON_COLORS": "0"},
        check=False,
        timeout=30,
    )


def test_clean_with_no_python_files_or_no_duplicates(tmp_path: Path) -> None:
    (tmp_path / "ignored.txt").write_text("not Python!", encoding="utf-8")
    empty = _run(tmp_path, "check")
    (tmp_path / "single.py").write_text("def unique(): pass\n", encoding="utf-8")
    unique = _run(tmp_path, "check")
    for result in (empty, unique):
        assert (result.returncode, result.stdout, result.stderr) == (0, "", "")


def test_recursive_groups_are_sorted_repeatable_and_read_only(tmp_path: Path) -> None:
    (tmp_path / "tests").mkdir()
    sources = {
        "z.py": "def third(item): return item.total\ndef last(value): return value + 1\n",
        "tests/case.py": "\n# formatting differs\ndef second(y):\n    return (y.total)\n",
        "a.py": "def first(x): return x.total\ndef add(a): return a + 1\n",
    }
    for path, source in sources.items():
        (tmp_path / path).write_text(source, encoding="utf-8")

    expected = (
        "Duplicate group 1 (100%, priority 1.00):\n"
        "  a.py:1: first\n"
        "  tests/case.py:3: second\n"
        "  z.py:1: third\n"
        "Duplicate group 2 (100%, priority 1.00):\n"
        "  a.py:2: add\n"
        "  z.py:2: last\n"
    )
    for _ in range(2):
        result = _run(tmp_path, "check")
        assert (result.returncode, result.stdout, result.stderr) == (1, expected, "")
    assert {
        file.relative_to(tmp_path).as_posix(): file.read_text(encoding="utf-8")
        for file in tmp_path.rglob("*")
        if file.is_file()
    } == sources


def test_groups_async_methods_and_nested_functions(tmp_path: Path) -> None:
    (tmp_path / "mixed.py").write_text(
        "class Reader:\n"
        "    async def method(self): return self.total\n"
        "def enclosing():\n"
        "    async def nested(arg): return arg.total\n"
        "async def module(arg): return arg.total\n"
        "def sync(arg): return arg.total\n",
        encoding="utf-8",
    )
    result = _run(tmp_path, "duplicates")
    assert (result.returncode, result.stderr) == (1, "")
    header, method, nested, module = result.stdout.splitlines()
    assert header == "Duplicate group 1 (100%, priority 1.00):"
    assert method == "  mixed.py:2: Reader.method"
    assert nested in (
        "  mixed.py:4: enclosing.nested",
        "  mixed.py:4: enclosing.<locals>.nested",
    )
    assert module == "  mixed.py:5: module"


def test_nested_captures_are_relative_to_the_compared_function(tmp_path: Path) -> None:
    (tmp_path / "nested.py").write_text(
        "def outer(x):\n"
        "    def inner(): return x\n"
        "    return inner\n"
        "def equivalent(y):\n"
        "    def renamed(): return y\n"
        "    return renamed\n",
        encoding="utf-8",
    )
    result = _run(tmp_path, "duplicates")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  nested.py:1: outer",
        "  nested.py:4: equivalent",
    ]


def test_binding_reuse_and_fixed_names_remain_significant(tmp_path: Path) -> None:
    (tmp_path / "distinct.py").write_text(
        "def repeated(x, y): return x.total + x.total\n"
        "def different(x, y): return x.total + y.total\n"
        "def different_attribute(u, v): return u.price + u.price\n"
        "def global_name(): return tax\n"
        "def other_global(): return discount\n",
        encoding="utf-8",
    )
    result = _run(tmp_path, "similar", "--min-similarity", "100")
    assert (result.returncode, result.stdout, result.stderr) == (0, "", "")


def test_similarity_defaults_scores_and_exact_mode(tmp_path: Path) -> None:
    body = (
        "    item = parse(raw)\n"
        "    prepared = prepare(item.payload, strict=True)\n"
        "    record(prepared.id, item.timestamp)\n"
        "    result = finalize(prepared, item.owner)\n"
        "    audit(result.status, prepared.id, item.owner)\n"
        "    return result.summary()\n"
    )
    (tmp_path / "source.py").write_text(
        f"def a(raw):\n{body}\n"
        f"def b(value):\n    validate(value)\n{body.replace('raw', 'value')}\n"
        f"def c(value):\n{body.replace('raw', 'value')}\n"
        "def unrelated():\n    return 'different'\n",
        encoding="utf-8",
    )

    similar = _run(tmp_path, "similar")
    check = _run(tmp_path, "check")
    explicit = _run(tmp_path, "similar", "--min-similarity", "90")
    exact = _run(tmp_path, "duplicates")
    exact_threshold = _run(tmp_path, "similar", "--min-similarity", "100")

    assert (similar.returncode, similar.stderr) == (1, "")
    assert (check.returncode, check.stdout, check.stderr) == (1, similar.stdout, "")
    assert (explicit.returncode, explicit.stdout, explicit.stderr) == (
        1,
        similar.stdout,
        "",
    )
    assert (exact.returncode, exact.stderr) == (1, "")
    assert (
        exact_threshold.returncode,
        exact_threshold.stdout,
        exact_threshold.stderr,
    ) == (
        1,
        exact.stdout,
        "",
    )
    assert exact.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 6.00):",
        "  source.py:1: a",
        "  source.py:18: c",
    ]
    near, *members = similar.stdout.splitlines()
    score_text, priority = (
        near.removeprefix("Similar group 1 (").removesuffix("):").split("%, priority ")
    )
    score = float(score_text)
    assert priority == f"{6 * score / 100:.2f}"
    assert 90 <= score < 100
    assert members == [
        "  source.py:1: a",
        "  source.py:9: b",
        "  source.py:18: c",
    ]
    stricter = _run(tmp_path, "check", "--min-similarity", str(int(score) + 1))
    assert (stricter.returncode, stricter.stdout, stricter.stderr) == (
        1,
        exact.stdout,
        "",
    )


@pytest.mark.parametrize("value", ["0", "101", "90.5", "invalid"])
def test_invalid_similarity_threshold(tmp_path: Path, value: str) -> None:
    result = _run(tmp_path, "similar", "--min-similarity", value)
    assert (result.returncode, result.stdout) == (2, "")
    assert "expected an integer from 1 to 100" in result.stderr


def test_priority_ranks_longer_near_matches_ahead_of_short_duplicates(
    tmp_path: Path,
) -> None:
    (tmp_path / "source.py").write_text(
        "def getter_a(item): return item.value\n"
        "def getter_b(item): return item.value\n"
        'def longer_a(item):\n    """Read an item."""\n'
        "    if item.ready:\n        record(item)\n"
        "    return process(item, 1)\n"
        'def longer_b(item):\n    """Read an item."""\n'
        "    if item.ready:\n        record(item)\n"
        "    return process(item, 2)\n",
        encoding="utf-8",
    )

    result = _run(tmp_path, "similar")
    assert (result.returncode, result.stderr) == (1, "")
    near, *members = result.stdout.splitlines()
    score, priority = (
        near.removeprefix("Similar group 1 (").removesuffix("):").split("%, priority ")
    )
    assert priority == f"{3 * float(score) / 100:.2f}"
    assert members == [
        "  source.py:3: longer_a",
        "  source.py:8: longer_b",
        "Duplicate group 2 (100%, priority 1.00):",
        "  source.py:1: getter_a",
        "  source.py:2: getter_b",
    ]


@pytest.mark.parametrize("command", ["similar", "check"])
def test_clustering_handles_a_chain_of_near_matches(
    tmp_path: Path, command: str
) -> None:
    (tmp_path / "source.py").write_text(
        "def a(x): return process(x, 0, 0, 0, 0)\n"
        "def b(x): return process(x, 1, 0, 0, 0)\n"
        "def c(x): return process(x, 1, 1, 1, 1)\n",
        encoding="utf-8",
    )
    complete = _run(tmp_path, command)
    assert (complete.returncode, complete.stderr) == (1, "")
    assert complete.stdout.splitlines() == [
        "Similar group 1 (97.05%, priority 0.97):",
        "  source.py:1: a",
        "  source.py:2: b",
    ]

    connected = _run(tmp_path, command, "--clustering", "connected-components")
    assert (connected.returncode, connected.stderr) == (1, "")
    assert connected.stdout.splitlines() == [
        "Similar group 1 (weakest link 91.17%, priority 0.91):",
        "  source.py:1: a",
        "  source.py:2: b",
        "  source.py:3: c",
    ]


def test_default_cutoff_includes_a_match_at_90_percent(tmp_path: Path) -> None:
    (tmp_path / "source.py").write_text(
        "def first(item): item.total\ndef second(value): value.tax\n",
        encoding="utf-8",
    )

    match = _run(tmp_path, "check")
    assert (match.returncode, match.stderr) == (1, "")
    assert match.stdout.splitlines() == [
        "Similar group 1 (90.00%, priority 0.90):",
        "  source.py:1: first",
        "  source.py:2: second",
    ]

    stricter = _run(tmp_path, "similar", "--min-similarity", "91")
    assert (stricter.returncode, stricter.stdout, stricter.stderr) == (0, "", "")


def test_similarity_stays_above_cutoff_after_inserting_a_local(tmp_path: Path) -> None:
    body = (
        "    customer = resolve(order.customer_id)\n"
        "    plan = customer.active_plan()\n"
        "    total = sum(line.price * line.quantity for line in order.lines)\n"
        "    discount = plan.discount(total, customer.region)\n"
        "    tax = estimate_tax(customer.address, total - discount)\n"
        "    due = quantize(total - discount + tax)\n"
        "    audit(customer.id, order.id, plan.id, total, discount, tax, due)\n"
        "    return Invoice(customer.id, order.id, total, discount, tax, due)\n"
    )
    (tmp_path / "source.py").write_text(
        f"def invoice(order):\n{body}\n"
        f"def instrumented(order):\n    request = trace(order)\n{body}",
        encoding="utf-8",
    )

    similar = _run(tmp_path, "check")
    assert (similar.returncode, similar.stderr) == (1, "")
    assert similar.stdout.splitlines()[1:] == [
        "  source.py:1: invoice",
        "  source.py:11: instrumented",
    ]
    exact = _run(tmp_path, "duplicates")
    assert (exact.returncode, exact.stdout, exact.stderr) == (0, "", "")


def test_each_changed_slice_bound_counts_as_an_edit(tmp_path: Path) -> None:
    body = "".join(
        f"    result_{i} = records[index:]\n    emit(result_{i})\n" for i in range(10)
    )
    (tmp_path / "source.py").write_text(
        f"def first(records, index):\n{body}\n"
        f"def second(records, index):\n{body.replace('index:', ':index')}",
        encoding="utf-8",
    )

    result = _run(tmp_path, "similar", "--min-similarity", "98")
    assert (result.returncode, result.stdout, result.stderr) == (0, "", "")
    result = _run(tmp_path, "similar")
    assert (result.returncode, result.stderr) == (1, "")
    assert "source.py:1: first" in result.stdout
    assert "source.py:23: second" in result.stdout


def test_dense_similarity_scan_reports_one_group() -> None:
    size = 100
    session = _native.ScanSession(90)
    source = "".join(f"def case_{i}(x): return process(x, {i})\n" for i in range(size))
    assert not session.add_file("source.py", source)

    expected = [(9473, 1, [("source.py", i + 1, f"case_{i}") for i in range(size)])]
    assert session.similarity_groups("complete-linkage") == expected
    assert session.similarity_groups("connected-components") == expected


def test_parse_and_scope_errors_take_precedence_over_duplicates(tmp_path: Path) -> None:
    (tmp_path / "parsed.py").write_text(
        "def first(a): return a\ndef second(b): return b\n", encoding="utf-8"
    )
    (tmp_path / "bad_parse.py").write_text(
        "def hidden(x): return x\ndef broken(:\n", encoding="utf-8"
    )
    (tmp_path / "bad_scope.py").write_text(
        "def invalid():\n    nonlocal missing\n    return missing\n", encoding="utf-8"
    )
    result = _run(tmp_path, "check")
    assert result.returncode == 2
    assert "bad_parse.py:2:" in result.stderr
    assert "bad_scope.py:2:" in result.stderr
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  parsed.py:1: first",
        "  parsed.py:2: second",
    ]


@pytest.mark.parametrize(
    "invalid_line",
    ['value = "\x00"', "value = 1" + " + 1" * 10_000],
    ids=["nul-in-string", "deep-binary-tree"],
)
def test_unsafe_source_is_reported_without_losing_other_groups(
    tmp_path: Path, invalid_line: str
) -> None:
    (tmp_path / "bad.py").write_text(
        f"def hidden(x): return x\n\n{invalid_line}\n", encoding="utf-8"
    )
    (tmp_path / "good_a.py").write_text("def first(a): return a\n", encoding="utf-8")
    (tmp_path / "good_b.py").write_text("def second(b): return b\n", encoding="utf-8")

    result = _run(tmp_path, "check")
    assert result.returncode == 2, result.stderr
    assert result.stderr.startswith("bad.py:")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  good_a.py:1: first",
        "  good_b.py:1: second",
    ]


def test_pep263_and_decode_errors(tmp_path: Path) -> None:
    latin = tmp_path / "latin.py"
    source = '# café coding: latin-1\ndef first(): return "café"\n'
    data = source.encode("latin-1")
    latin.write_bytes(data)
    (tmp_path / "utf8.py").write_text(
        'def second(): return "café"\n', encoding="utf-8-sig"
    )
    (tmp_path / "bad_decode.py").write_bytes(b"# comment\n\n# \xff\n")
    (tmp_path / "bad_cookie.py").write_bytes(b"# caf\xe9 coding: biopsy-unknown\n")
    result = _run(tmp_path, "check")
    assert result.returncode == 2
    assert "bad_decode.py:" in result.stderr
    assert "bad_cookie.py:" in result.stderr
    assert "unknown encoding" in result.stderr
    assert "biopsy-unknown" in result.stderr
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  latin.py:2: first",
        "  utf8.py:1: second",
    ]
    assert _cli._read_source(latin) == source
    assert latin.read_bytes() == data


@pytest.mark.parametrize(
    ("separator", "ending"),
    [(b"\n", b"\n"), (b"\r\n", b"\r\n"), (b"\r", b"\r"), (b"\r", b"\r\n")],
    ids=["lf", "crlf", "cr", "mixed"],
)
@pytest.mark.parametrize("first_line", [b"", b"# leading comment", b"# caf\xe9"])
def test_second_line_encoding_cookie(
    tmp_path: Path, first_line: bytes, separator: bytes, ending: bytes
) -> None:
    (tmp_path / "latin.py").write_bytes(
        first_line
        + separator
        + b"# coding: latin-1"
        + ending
        + b'def first(): return "caf\xe9"'
        + ending
    )
    (tmp_path / "utf8.py").write_text('def second(): return "café"\n', encoding="utf-8")
    result = _run(tmp_path, "check")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  latin.py:3: first",
        "  utf8.py:1: second",
    ]


def test_third_line_encoding_cookie_is_ignored_with_bare_cr(tmp_path: Path) -> None:
    (tmp_path / "ignored_cookie.py").write_bytes(
        b"# leading comment\r\r# coding: biopsy-unknown\rdef unique(): pass\r"
    )
    result = _run(tmp_path, "check")
    assert (result.returncode, result.stdout, result.stderr) == (0, "", "")

    (tmp_path / "late_latin.py").write_bytes(
        b'# leading comment\r\r# coding: latin-1\rdef unique(): return "caf\xe9"\r'
    )
    result = _run(tmp_path, "check")
    assert (result.returncode, result.stdout) == (2, "")
    assert result.stderr.startswith("late_latin.py:")


def test_bom_and_second_line_encoding_cookie_with_bare_cr(tmp_path: Path) -> None:
    (tmp_path / "match.py").write_text(
        '# café\r# coding: utf-8\rdef unique(): return "café"\r',
        encoding="utf-8-sig",
    )
    match = _run(tmp_path, "check")
    assert (match.returncode, match.stdout, match.stderr) == (0, "", "")

    (tmp_path / "conflict.py").write_bytes(
        b"\xef\xbb\xbf# caf\xe9\r# coding: latin-1\rdef unique(): pass\r"
    )
    conflict = _run(tmp_path, "check")
    assert (conflict.returncode, conflict.stdout) == (2, "")
    assert conflict.stderr.startswith("conflict.py:")
    assert "encoding problem" in conflict.stderr


@pytest.mark.parametrize(
    "source",
    [b"# caf\xe9\n", b"pass  # caf\xe9\n# coding: latin-1\n"],
    ids=["missing-cookie", "cookie-after-code"],
)
def test_non_utf8_header_without_active_cookie_is_rejected(
    tmp_path: Path, source: bytes
) -> None:
    (tmp_path / "bad.py").write_bytes(source)
    result = _run(tmp_path, "check")
    assert (result.returncode, result.stdout) == (2, "")
    assert result.stderr.startswith("bad.py:")


def test_excluded_directories_are_not_scanned(tmp_path: Path) -> None:
    for name in (".git", ".venv", "__pycache__", ".ruff_cache"):
        directory = tmp_path / "child" / name
        directory.mkdir(parents=True)
        (directory / "broken.py").write_text("def broken(:\n", encoding="utf-8")
    result = _run(tmp_path, "check")
    assert (result.returncode, result.stdout, result.stderr) == (0, "", "")


def _make_empty_git_repository(directory: Path) -> None:
    git_dir = directory / ".git"
    (git_dir / "objects").mkdir(parents=True)
    (git_dir / "refs").mkdir()
    (git_dir / "HEAD").write_text("ref: refs/heads/main\n", encoding="utf-8")


@pytest.mark.parametrize("repository", [False, True], ids=["standalone", "no-index"])
def test_recursive_scan_respects_nested_gitignores(
    tmp_path: Path, repository: bool
) -> None:
    if repository:
        _make_empty_git_repository(tmp_path)

    sources = {
        ".gitignore": "/anchored.py\ngenerated_*.py\nignored/\n",
        "anchored.py": "def broken(:\n",
        "ignored/.gitignore": "!broken.py\n",
        "ignored/broken.py": "def broken(:\n",
        "local_only.py": "def first(): pass\n",
        "nested/.gitignore": "!generated_keep.py\nlocal_only.py\n",
        "nested/anchored.py": "def second(): pass\n",
        "nested/generated_drop.py": "def broken(:\n",
        "nested/generated_keep.py": "def third(): pass\n",
        "nested/local_only.py": "def broken(:\n",
    }
    for path, source in sources.items():
        file = tmp_path / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(source, encoding="utf-8")

    result = _run(tmp_path, "check")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  local_only.py:1: first",
        "  nested/anchored.py:1: second",
        "  nested/generated_keep.py:1: third",
    ]


def test_explicit_directory_scan_respects_parent_gitignore(tmp_path: Path) -> None:
    (tmp_path / ".gitignore").write_text("/src/hidden.py\n", encoding="utf-8")
    target = tmp_path / "src"
    target.mkdir()
    (target / "hidden.py").write_text("def broken(:\n", encoding="utf-8")
    (target / "visible.py").write_text(
        "def first(): pass\ndef second(): pass\n", encoding="utf-8"
    )

    result = _run(tmp_path, "check", "src")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  src/visible.py:1: first",
        "  src/visible.py:2: second",
    ]


@pytest.mark.parametrize("marker", ["git-directory", "worktree-pointer", "git-symlink"])
@pytest.mark.parametrize(
    "target", [None, "nested", "nested/src"], ids=["default", "repo", "subdirectory"]
)
def test_outer_gitignore_stops_at_nested_repository(
    tmp_path: Path, marker: str, target: str | None
) -> None:
    _make_empty_git_repository(tmp_path)
    nested = tmp_path / "nested"
    if marker == "git-directory":
        _make_empty_git_repository(nested)
    elif marker == "git-symlink":
        metadata = tmp_path / "metadata"
        _make_empty_git_repository(metadata)
        nested.mkdir()
        try:
            (nested / ".git").symlink_to(metadata / ".git", target_is_directory=True)
        except (NotImplementedError, OSError):
            pytest.skip("symlinks are unavailable")
    else:
        nested.mkdir()
        # A linked worktree has its own HEAD and uses the outer repo's objects/refs.
        git_dir = tmp_path / ".git" / "worktrees" / nested.name
        git_dir.mkdir(parents=True)
        (git_dir / "HEAD").write_text("ref: refs/heads/nested\n", encoding="utf-8")
        (git_dir / "commondir").write_text("../..\n", encoding="utf-8")
        (git_dir / "gitdir").write_text(f"{nested / '.git'}\n", encoding="utf-8")
        (nested / ".git").write_text(
            "gitdir: ../.git/worktrees/nested\n", encoding="utf-8"
        )

    sources = {
        ".gitignore": "/nested/src/anchored.py\ngenerated/\n",
        "nested/.gitignore": "/src/local.py\n",
        "nested/src/anchored.py": "def anchored(): pass\n",
        "nested/src/generated/copy.py": "def generated(): pass\n",
        "nested/src/local.py": "def broken(:\n",
        "sibling/generated/bad.py": "def broken(:\n",
        "sibling/local.py": "def sibling(): pass\n",
    }
    for path, source in sources.items():
        file = tmp_path / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(source, encoding="utf-8")

    result = _run(tmp_path, "check", *(() if target is None else (target,)))
    expected = [
        "Duplicate group 1 (100%, priority 1.00):",
        "  nested/src/anchored.py:1: anchored",
        "  nested/src/generated/copy.py:1: generated",
    ]
    if target is None:
        expected.append("  sibling/local.py:1: sibling")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == expected


@pytest.mark.parametrize("marker", ["empty-directory", "bogus-pointer"])
@pytest.mark.parametrize(
    "target", [None, "nested", "nested/src"], ids=["default", "nested", "subdirectory"]
)
def test_outer_gitignore_applies_past_invalid_git_marker(
    tmp_path: Path, marker: str, target: str | None
) -> None:
    _make_empty_git_repository(tmp_path)
    nested = tmp_path / "nested"
    src = nested / "src"
    src.mkdir(parents=True)
    if marker == "empty-directory":
        (nested / ".git").mkdir()
    else:
        # The pointer resolves to an existing directory, but not Git metadata.
        (nested / ".git").write_text("gitdir: src\n", encoding="utf-8")
    (tmp_path / ".gitignore").write_text("/nested/src/hidden.py\n", encoding="utf-8")
    (src / "hidden.py").write_text("def broken(:\n", encoding="utf-8")
    (src / "visible.py").write_text(
        "def first(): pass\ndef second(): pass\n", encoding="utf-8"
    )

    result = _run(tmp_path, "check", *(() if target is None else (target,)))
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  nested/src/visible.py:1: first",
        "  nested/src/visible.py:2: second",
    ]


@pytest.mark.parametrize(
    ("pattern", "scanned", "ignored"),
    [
        pytest.param("/{a,b}.py", ("a.py", "b.py"), ("{a,b}.py",), id="literal-braces"),
        pytest.param(
            "/a[!x]b.py", ("a/b.py", "axb.py"), ("acb.py",), id="class-no-slash"
        ),
        pytest.param("/[[:digit:]].py", ("x.py",), ("7.py",), id="posix-class"),
        pytest.param(
            "/a/***/z.py",
            ("z.py",),
            ("a/z.py", "a/b/z.py", "a/b/c/z.py"),
            id="recursive-star-run",
        ),
        pytest.param("/tab.py\t", ("tab.py",), (), id="trailing-tab-is-literal"),
        pytest.param(
            "/escaped\\ \\   ",
            ("escaped/child.py", "escaped /child.py"),
            ("escaped  /child.py",),
            marks=pytest.mark.skipif(
                os.name == "nt", reason="Windows trims trailing spaces"
            ),
            id="escaped-spaces-before-unescaped-spaces",
        ),
    ],
)
def test_gitignore_pattern_matching(
    tmp_path: Path, pattern: str, scanned: tuple[str, ...], ignored: tuple[str, ...]
) -> None:
    _make_empty_git_repository(tmp_path)
    (tmp_path / ".gitignore").write_text(f"{pattern}\n", encoding="utf-8")
    for path in (*scanned, *ignored, "reference.py"):
        file = tmp_path / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text("def copy(): pass\n", encoding="utf-8")

    result = _run(tmp_path, "check")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        *(f"  {path}:1: copy" for path in sorted((*scanned, "reference.py"))),
    ]


def test_explicit_file_scan_overrides_gitignore(tmp_path: Path) -> None:
    (tmp_path / ".gitignore").write_text("ignored.py\n", encoding="utf-8")
    (tmp_path / "ignored.py").write_text(
        "def first(): pass\ndef second(): pass\n", encoding="utf-8"
    )

    explicit = _run(tmp_path, "check", "ignored.py")
    assert (explicit.returncode, explicit.stderr) == (1, "")
    assert explicit.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  ignored.py:1: first",
        "  ignored.py:2: second",
    ]
    recursive = _run(tmp_path, "check")
    assert (recursive.returncode, recursive.stdout, recursive.stderr) == (0, "", "")


def test_no_respect_gitignore_includes_ignored_files(tmp_path: Path) -> None:
    (tmp_path / ".gitignore").write_text("generated/\n", encoding="utf-8")
    generated = tmp_path / "generated"
    generated.mkdir()
    (generated / "copy.py").write_text("def first(): pass\n", encoding="utf-8")
    (generated / ".gitignore").write_text("copy.py\n", encoding="utf-8")
    (tmp_path / "source.py").write_text("def second(): pass\n", encoding="utf-8")
    (tmp_path / ".venv").mkdir()
    (tmp_path / ".venv" / "bad.py").write_text("def broken(:\n", encoding="utf-8")

    default = _run(tmp_path, "check", "--respect-gitignore")
    assert (default.returncode, default.stdout, default.stderr) == (0, "", "")
    override = _run(tmp_path, "check", ".", "--no-respect-gitignore")
    assert (override.returncode, override.stderr) == (1, "")
    assert override.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  generated/copy.py:1: first",
        "  source.py:1: second",
    ]


def test_scan_does_not_use_dot_ignore_or_global_gitignore(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    home = tmp_path / "home"
    config = home / ".config"
    (config / "git").mkdir(parents=True)
    (config / "git" / "ignore").write_text("global.py\n", encoding="utf-8")
    monkeypatch.setenv("HOME", str(home))
    monkeypatch.setenv("XDG_CONFIG_HOME", str(config))
    monkeypatch.setenv("GIT_CONFIG_GLOBAL", "")
    monkeypatch.setenv("GIT_CONFIG_SYSTEM", "")

    project = tmp_path / "project"
    _make_empty_git_repository(project)
    (project / ".ignore").write_text("local.py\n", encoding="utf-8")
    (project / "global.py").write_text("def first(): pass\n", encoding="utf-8")
    (project / "local.py").write_text("def second(): pass\n", encoding="utf-8")

    result = _run(project, "check")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  global.py:1: first",
        "  local.py:1: second",
    ]


def test_file_and_directory_symlinks_are_not_scanned(tmp_path: Path) -> None:
    project = tmp_path / "project"
    project.mkdir()
    external = tmp_path / "external"
    external.mkdir()
    bad = external / "bad.py"
    bad.write_text("def broken(:\n", encoding="utf-8")
    try:
        (project / "file.py").symlink_to(bad)
        (project / "directory").symlink_to(external, target_is_directory=True)
        (project / "dangling.py").symlink_to(tmp_path / "missing.py")
    except (NotImplementedError, OSError):
        pytest.skip("symlinks are unavailable")
    result = _run(project, "check")
    assert (result.returncode, result.stdout, result.stderr) == (0, "", "")
    for link in ("file.py", "directory", "dangling.py"):
        result = _run(project, "check", link)
        assert (result.returncode, result.stdout) == (2, "")
        assert result.stderr.startswith(f"{link}:")
        assert "symlink" in result.stderr


def test_io_errors_are_reported_and_scan_continues(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    (tmp_path / "good.py").write_text(
        "def first(a): return a\ndef second(b): return b\n", encoding="utf-8"
    )
    monkeypatch.chdir(tmp_path)
    read_source = _cli._read_source

    def discover(_root: Path, respect_gitignore: bool) -> list[tuple[str, str | None]]:
        assert respect_gitignore
        return [
            ("blocked", "cannot traverse"),
            ("unreadable.py", None),
            ("good.py", None),
        ]

    def read(path: Path) -> str:
        if path == Path("unreadable.py"):
            raise PermissionError("cannot read")
        return read_source(path)

    with monkeypatch.context() as patch:
        patch.setattr(_native, "discover_python_files", discover)
        patch.setattr(_cli, "_read_source", read)
        assert _cli.main(["check"]) == 2
    captured = capsys.readouterr()
    assert "blocked: cannot traverse" in captured.err
    assert "unreadable.py: cannot read" in captured.err
    assert "  good.py:1: first" in captured.out
    assert "  good.py:2: second" in captured.out


@pytest.mark.skipif(
    os.name == "nt", reason="Windows disallows control characters in paths"
)
def test_control_sequences_are_not_emitted_verbatim(tmp_path: Path) -> None:
    (tmp_path / "bad\n\x1b.py").write_text("def invalid(:\n", encoding="utf-8")
    (tmp_path / "good\n\x1b.py").write_text(
        "def first(): pass\ndef second(): pass\n", encoding="utf-8"
    )
    result = _run(tmp_path, "check")
    assert result.returncode == 2
    assert r"good\n\x1b.py:1: first" in result.stdout
    assert r"bad\n\x1b.py:1:" in result.stderr
    assert "\x1b" not in result.stdout + result.stderr


def test_surrogate_path_does_not_collide_with_literal_escape(tmp_path: Path) -> None:
    try:
        (tmp_path / "odd\udcff.py").write_text("def first(): pass\n", encoding="utf-8")
    except (OSError, UnicodeError):
        pytest.skip("filesystem does not allow this surrogate path")
    (tmp_path / r"odd\udcff.py").write_text("def second(): pass\n", encoding="utf-8")
    result = _run(tmp_path, "check")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        r"  odd\\udcff.py:1: second",
        r"  odd\udcff.py:1: first",
    ]


@pytest.mark.parametrize("absolute", [False, True])
def test_check_scans_only_the_selected_directory(
    tmp_path: Path, absolute: bool
) -> None:
    target = tmp_path / "source files"
    (target / "sub").mkdir(parents=True)
    (target / "a.py").write_text("def first(x): return x.total\n", encoding="utf-8")
    (target / "sub" / "b.py").write_text(
        "def second(y): return y.total\n", encoding="utf-8"
    )
    (tmp_path / "outside.py").write_text("def bad(:\n", encoding="utf-8")

    path = target if absolute else target.relative_to(tmp_path)
    result = _run(tmp_path, "check", str(path))
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        f"  {(path / 'a.py').as_posix()}:1: first",
        f"  {(path / 'sub' / 'b.py').as_posix()}:1: second",
    ]


def test_check_scans_one_python_file(tmp_path: Path) -> None:
    (tmp_path / "sample.py").write_text(
        "def first(x): return x\ndef second(y): return y\n", encoding="utf-8"
    )
    (tmp_path / "outside.py").write_text("def bad(:\n", encoding="utf-8")

    result = _run(tmp_path, "check", "sample.py")
    assert (result.returncode, result.stderr) == (1, "")
    assert result.stdout.splitlines() == [
        "Duplicate group 1 (100%, priority 1.00):",
        "  sample.py:1: first",
        "  sample.py:2: second",
    ]


@pytest.mark.parametrize("name", ["missing.py", "notes.txt"])
def test_check_rejects_an_invalid_target(tmp_path: Path, name: str) -> None:
    (tmp_path / "notes.txt").touch()
    result = _run(tmp_path, "check", name)
    assert (result.returncode, result.stdout) == (2, "")
    assert result.stderr.startswith(f"{name}:")


def test_usage_errors(tmp_path: Path) -> None:
    for args in ((), ("bogus",), ("check", ".", "extra\x1b")):
        result = _run(tmp_path, *args)
        assert (result.returncode, result.stdout) == (2, "")
        assert "usage:" in result.stderr
        assert "\x1b" not in result.stderr
