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


def test_loop_io_follows_a_keyword_argument_into_an_imported_helper(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("queries.py").write_text(
        """\
from sqlalchemy import select
from sqlalchemy.orm import Session

def load_user(session: Session, *, user_id: int):
    statement = select(User).where(User.id == user_id)
    return session.scalar(statement)
""",
        encoding="utf-8",
    )
    Path("app.py").write_text(
        """\
from queries import load_user as load

for user_id in ids:
    load(session, user_id=user_id)
""",
        encoding="utf-8",
    )
    assert _cli.main(["loop-io"]) == 0
    assert capsys.readouterr().out == (
        "app.py:4: loop value user_id reaches sqlalchemy.orm.Session.scalar() "
        "through load_user(), which can perform I/O per iteration (see queries.py:6)\n"
    )
    assert _cli.main(["loop-io", "app.py"]) == 0
    assert capsys.readouterr().out == ""


def test_loop_io_only_follows_executed_calls_within_one_helper(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("sample.py").write_text(
        """\
import httpx
import requests

async def fetch(client, url, /):
    return await client.get(url)

def inner(url):
    return requests.get(url)

def outer(url):
    return inner(url)

def generate(url):
    yield requests.get(url)

async def example(urls):
    async with httpx.AsyncClient() as client:
        async for url in urls:
            fetch(client, url)
            await fetch(client, url)
            outer(url)
            generate(url)
            if False:
                await client.get(url)
""",
        encoding="utf-8",
    )
    assert _cli.main(["loop-io"]) == 0
    assert capsys.readouterr().out == (
        "sample.py:20: loop value url reaches httpx.AsyncClient.get() through fetch(), "
        "which can perform I/O per iteration (see sample.py:5)\n"
    )


def test_loop_io_uses_values_from_try_body_in_else_and_respects_shadowing(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    path = tmp_path / "sample.py"
    path.write_text(
        """\
import requests

for url in urls:
    try:
        url = 'fixed'
    except CustomError as url:
        requests.get(url)
    else:
        requests.get(url)

for url in urls:
    match obj:
        case {'url': url}:
            requests.get(url)
""",
        encoding="utf-8",
    )
    assert _cli.main(["loop-io", str(path)]) == 0
    assert capsys.readouterr().out == ""
