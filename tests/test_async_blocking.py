from pathlib import Path

import pytest

from biopsy import _cli


def test_blocking_follows_helpers_into_another_file(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("media.py").write_text(
        """\
from subprocess import run as execute

def duration(path):
    return float(probe(path).stdout)

def probe(path):
    return execute(["ffprobe", path], capture_output=True)
""",
        encoding="utf-8",
    )
    Path("app.py").write_text(
        """\
import media

class Upload:
    async def save(self, path):
        media.probe(path)
        return media.duration(path)
""",
        encoding="utf-8",
    )
    assert _cli.main(["blocking"]) == 0
    assert capsys.readouterr().out == (
        "app.py:5: async save() can block the event loop: "
        "probe() calls subprocess.run() (see media.py:7)\n"
        "app.py:6: async save() can block the event loop: "
        "duration() -> probe() calls subprocess.run() (see media.py:7)\n"
    )
    assert _cli.main(["blocking", "app.py"]) == 0
    assert capsys.readouterr().out == ""
    assert _cli.main(["check"]) == 0
    assert capsys.readouterr().out == ""


def test_blocking_follows_at_most_three_helpers(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("sample.py").write_text(
        """\
import time

def first():
    time.sleep(1)

def second():
    first()

def third():
    second()

def fourth():
    third()

async def reported():
    third()

async def too_deep():
    fourth()
""",
        encoding="utf-8",
    )
    assert _cli.main(["blocking"]) == 0
    assert capsys.readouterr().out == (
        "sample.py:16: async reported() can block the event loop: "
        "third() -> second() -> first() calls time.sleep() (see sample.py:4)\n"
    )


@pytest.mark.parametrize(
    ("body", "expected"),
    [
        ("helper()", True),
        ("if ready:\n    value = f'{helper()}'", True),
        ("[helper() for _ in range(3)]", True),
        ("{str(item): time for item in [1] if helper()}", True),
        ("[helper() for helper in ready]", False),
        ("[time.helper() for time in ready]", False),
        ("[[0 for helper in ready] for _ in [helper()]]", True),
        ("(helper() for _ in range(3))", False),
        ("def nested():\n    helper()\nnested()", True),
        ("def nested():\n    helper()", False),
        ("await asyncio.to_thread(helper)", False),
        ("await asyncio.to_thread(lambda: helper())", False),
        ("time.sleep(1)", False),
        ("await coroutine()", False),
        ("cached()", False),
        ("ticks()", False),
        ("client.wait()", False),
        ("helper = print\nhelper()", False),
    ],
)
def test_blocking_only_follows_plain_helpers_that_run(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], body: str, expected: bool
) -> None:
    path = tmp_path / "sample.py"
    path.write_text(
        """\
import asyncio
import functools
import time

def helper():
    time.sleep(1)

@functools.cache
def cached():
    time.sleep(1)

def ticks():
    yield time.sleep(1)

async def coroutine():
    time.sleep(1)

class Client:
    def wait(self):
        time.sleep(1)

async def example(ready, client: Client):
"""
        + "".join(f"    {line}\n" for line in body.splitlines()),
        encoding="utf-8",
    )
    assert _cli.main(["blocking", str(path)]) == 0
    assert bool(capsys.readouterr().out) is expected


@pytest.mark.parametrize(
    ("imports", "call", "expected"),
    [
        ("import httpx", "httpx.get(url)", True),
        ("from requests import post", "post(url)", True),
        ("import os", "os.system('true')", True),
        ("import subprocess as sp", "sp.check_output(['true'])", True),
        ("from time import sleep as pause", "pause(1)", True),
        ("import urllib.request", "urllib.request.urlopen(url)", True),
        ("from urllib import request", "request.urlopen(url)", True),
        ("import subprocess", "subprocess.Popen(['true'])", False),
        ("import requests", "requests.Session()", False),
        ("import asyncio", "asyncio.sleep(1)", False),
        ("", "open(url)", False),
        ("import requests", "requests = fake\n    requests.get(url)", False),
    ],
)
def test_blocking_recognizes_known_calls(
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
    imports: str,
    call: str,
    expected: bool,
) -> None:
    path = tmp_path / "sample.py"
    path.write_text(
        f"{imports}\ndef helper(url):\n    {call}\n"
        "\nasync def example(url):\n    helper(url)\n",
        encoding="utf-8",
    )
    assert _cli.main(["blocking", str(path)]) == 0
    assert bool(capsys.readouterr().out) is expected
