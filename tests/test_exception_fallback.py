from pathlib import Path

import pytest

from biopsy import _cli


def test_exception_fallback_reports_two_locations_and_is_advisory(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("sample.py").write_text(
        """\
def items():
    try:
        load()
    except (CustomError, ValueError):
        log_error()
        return []
    else:
        if is_empty():
            return []
        return data()
""",
        encoding="utf-8",
    )
    assert _cli.main(["exception-fallback"]) == 0
    assert capsys.readouterr().out == (
        "sample.py:6: except (CustomError, ValueError) returns [], which is also "
        "returned on a normal path (see sample.py:9)\n"
    )
    assert _cli.main(["check"]) == 0
    assert capsys.readouterr().out == ""

    Path("invalid.py").write_text("def broken(", encoding="utf-8")
    assert _cli.main(["exception-fallback", "--report-only"]) == 2
    captured = capsys.readouterr()
    assert "sample.py:6:" in captured.out
    assert "invalid.py:1:" in captured.err


@pytest.mark.parametrize(
    ("body", "expected"),
    [
        ("try:\n    load()\nexcept:\n    return None\nreturn None", True),
        ("try:\n    return \"\"\nexcept CustomError:\n    return ''", True),
        ("try:\n    return []\nexcept CustomError:\n    return ()", False),
        ("try:\n    return []\nexcept CustomError:\n    raise", False),
        ("try:\n    return data()\nexcept CustomError:\n    return []", False),
        ("try:\n    raise OSError\nexcept OSError:\n    return {}\nreturn {}", False),
        (
            "try:\n    return []\nexcept OSError:\n    return []\nfinally:\n    return ()",
            False,
        ),
        (
            "try:\n    return []\nexcept OSError:\n    return []\nfinally:\n    cleanup()",
            True,
        ),
        (
            (
                "try:\n    return []\nexcept OSError:\n    return []\n"
                "finally:\n    if False:\n        return ()"
            ),
            True,
        ),
        (
            (
                "try:\n    if False:\n        return []\n    return data()\n"
                "except OSError:\n    return []"
            ),
            False,
        ),
        (
            "try:\n    if cond:\n        return []\n    return ()\nexcept OSError:\n    return []",
            True,
        ),
    ],
)
def test_exception_fallback_requires_matching_reachable_explicit_returns(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], body: str, expected: bool
) -> None:
    path = tmp_path / "sample.py"
    path.write_text(
        "def example():\n" + "".join(f"    {line}\n" for line in body.splitlines()),
        encoding="utf-8",
    )
    assert _cli.main(["exception-fallback", str(path)]) == 0
    assert bool(capsys.readouterr().out) is expected
