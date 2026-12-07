from pathlib import Path

import pytest

from biopsy import _cli


def test_module_size_counts_code_beside_docstrings_and_comment_like_data(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    lines = [
        "(",
        '    "module"  # comment within the docstring expression',
        '    " documentation"',
        "); import os",
        "# comment-only line",
        "  ",
        "class A:",
        '    """Class documentation.""";',
        "    def method(self):",
        '        """Function documentation.',
        "        Still a docstring.",
        '        """',
        '        payload = """text',
        "",
        "# this is string data",
        '"""  # inline comment',
        "        return payload",
    ]
    Path("sample.py").write_bytes("\r\n".join(lines).encode())

    assert _cli.main(["module-size", "--max-module-lines", "7"]) == 0
    assert capsys.readouterr().out == ""
    assert _cli.main(["module-size", "--max-module-lines", "6"]) == 1
    assert capsys.readouterr().out == "sample.py: module has 7 lines (limit 6)\n"


def test_check_runs_both_metrics_and_report_only_preserves_findings(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("large.py").write_text("value = 1\n" * 1001, encoding="utf-8")
    Path("nested.py").write_text(
        "def nested(x):\n"
        + "".join("    " * depth + "if x:\n" for depth in range(1, 7))
        + "    " * 7
        + "return x\n",
        encoding="utf-8",
    )
    Path("copies.py").write_text(
        "def first(): return 'copy'\ndef second(): return 'copy'\n", encoding="utf-8"
    )
    assert _cli.main(["check"]) == 1
    findings = capsys.readouterr().out
    assert "large.py: module has 1001 lines (limit 1000)\n" in findings
    assert "nested.py:1: nested has cognitive complexity 21 (limit 15)\n" in findings
    assert "Duplicate group 1 (100%, priority 1.00):" in findings

    assert _cli.main(["check", "--report-only"]) == 0
    assert capsys.readouterr().out == findings
    assert _cli.main(["duplicates", "--report-only"]) == 0
    assert capsys.readouterr().out.startswith(
        "Duplicate group 1 (100%, priority 1.00):"
    )

    Path("invalid.py").write_text("def broken(", encoding="utf-8")
    assert _cli.main(["check", "--report-only"]) == 2
    captured = capsys.readouterr()
    assert captured.out == findings
    assert "invalid.py:1:" in captured.err


def test_complexity_scores_nested_functions_independently(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("sample.py").write_text(
        """\
class Example:
    @decorate
    async def outer(self, a, b, c):
        if a and b and c:
            async def inner():
                match a:
                    case 1 if b or c:
                        if b:
                            return 1
                return 0
            return await inner()
        else:
            return 0
""",
        encoding="utf-8",
    )

    assert _cli.main(["complexity", "--max-complexity", "0"]) == 1
    assert capsys.readouterr().out.splitlines() == [
        "sample.py:3: Example.outer has cognitive complexity 3 (limit 0)",
        "sample.py:5: Example.outer.inner has cognitive complexity 4 (limit 0)",
    ]
    assert _cli.main(["complexity", "--max-complexity", "4"]) == 0
    assert capsys.readouterr().out == ""


def test_complexity_scores_python_control_flow_and_boolean_runs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("sample.py").write_text(
        """\
def shorthand(xs, a, b, c, d):
    return [x for x in xs if x]

def boolean_runs(a, b, c, d):
    return a or b and c or d

def handle(xs, a, b):
    try:
        with context():
            return 1 if a else 0
    except* ValueError:
        for x in xs:
            if x:
                use(x)
        else:
            use(b)
    else:
        use([x for x in xs if a and b])
    finally:
        if a:
            cleanup()
""",
        encoding="utf-8",
    )

    assert _cli.main(["complexity", "--max-complexity", "0"]) == 1
    assert capsys.readouterr().out.splitlines() == [
        "sample.py:4: boolean_runs has cognitive complexity 3 (limit 0)",
        "sample.py:7: handle has cognitive complexity 11 (limit 0)",
    ]


@pytest.mark.parametrize(
    ("command", "flag"),
    [("module-size", "--max-module-lines"), ("complexity", "--max-complexity")],
)
def test_metric_limits_reject_negative_values(
    command: str, flag: str, capsys: pytest.CaptureFixture[str]
) -> None:
    with pytest.raises(SystemExit) as exc:
        _cli.main([command, flag, "-1"])
    assert exc.value.code == 2
    assert "expected a nonnegative integer" in capsys.readouterr().err
