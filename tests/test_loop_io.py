from pathlib import Path

import pytest

from biopsy import _cli


def test_loop_io_follows_a_value_through_assignment(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("sample.py").write_text(
        """\
from requests import get as fetch

for item in items:
    url = f'https://example.test/{item}'
    fetch(url, timeout=5)
""",
        encoding="utf-8",
    )
    assert _cli.main(["loop-io"]) == 0
    assert capsys.readouterr().out == (
        "sample.py:5: loop value item reaches requests.get(), "
        "which can perform I/O per iteration (see sample.py:3)\n"
    )
    assert _cli.main(["check"]) == 0
    assert capsys.readouterr().out == ""


@pytest.mark.parametrize(
    ("imports", "setup", "call", "expected"),
    [
        ("import requests", "", "requests.get('fixed', {'item': item})", True),
        ("import requests", "", "requests.get('fixed', timeout=item)", False),
        ("import requests", "", "requests.post('fixed', None, {'item': item})", True),
        ("import requests", "requests = fake", "requests.get(item)", False),
        (
            "import httpx",
            "client = httpx.Client()",
            "client.put('fixed', json=item)",
            True,
        ),
        ("import httpx", "client = fake", "client.get(item)", False),
        (
            "import httpx",
            "client = httpx.AsyncClient()",
            "await client.get(item)",
            True,
        ),
        ("import httpx", "client = httpx.AsyncClient()", "client.get(item)", False),
        (
            "from sqlalchemy.orm import Session",
            "session = Session()",
            "session.execute('fixed', params={'item': item})",
            True,
        ),
        (
            "from sqlalchemy.orm import Session",
            "session = Session()",
            "session.add(item)",
            False,
        ),
        (
            "from sqlalchemy.ext.asyncio import AsyncSession",
            "session = AsyncSession()",
            "await session.scalars(item)",
            True,
        ),
    ],
)
def test_loop_io_library_calls_and_exclusions(
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    imports: str,
    setup: str,
    call: str,
    expected: bool,
) -> None:
    path = tmp_path / "sample.py"
    path.write_text(
        f"{imports}\nasync def example(items):\n    {setup}\n"
        f"    for item in items:\n        {call}\n",
        encoding="utf-8",
    )
    assert _cli.main(["loop-io", str(path)]) == 0
    assert bool(capsys.readouterr().out) is expected


def test_loop_io_ignores_calls_after_the_loop_and_after_value_is_overwritten(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    path = tmp_path / "sample.py"
    path.write_text(
        """\
import requests

for item in items:
    item = 'fixed'
    requests.get(item)
requests.get(item)
""",
        encoding="utf-8",
    )
    assert _cli.main(["loop-io", str(path)]) == 0
    assert capsys.readouterr().out == ""
