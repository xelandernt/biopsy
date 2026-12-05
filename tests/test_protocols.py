from pathlib import Path
from textwrap import dedent

import pytest

from biopsy import _cli


def test_usage_and_structural_scans(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("contracts.py").write_text(
        dedent("""\
        from typing import Protocol as Contract

        class Base(Contract):
            name: str

        class Closable(Base, Contract):
            def close(self, *, flush: bool = True) -> None: ...
        """),
        encoding="utf-8",
    )
    Path("implementations.py").write_text(
        dedent("""\
        from contracts import Closable as Port

        class Explicit(Port):
            name = "explicit"
            def close(self, *, flush: bool = True) -> None:
                close_explicit(flush)

        class Indirect(Explicit):
            pass

        class Writer:
            def __init__(self) -> None:
                self.name = "writer"

            def close(self, *, flush: bool = True) -> None:
                close_writer(flush)

        class Other:
            name = "other"

            def close(self, *, flush: bool = True) -> None:
                close_other(flush)

        class Wrong:
            name = "wrong"

            def close(self, *, flush: bool) -> None:
                close_wrong(flush)
        """),
        encoding="utf-8",
    )
    Path("uses.py").write_text(
        dedent("""\
        from typing import TYPE_CHECKING
        import implementations as impl

        if TYPE_CHECKING:
            from contracts import Closable as Port

        def create() -> "Port":
            item = impl.Writer()
            return item

        def consume(*, port: Port) -> None:
            port.close()

        consume(port=impl.Indirect())
        consume(port=impl.Wrong())
        """),
        encoding="utf-8",
    )

    expected = (
        "implementations.py:11: Writer implicitly implements contracts.Closable"
        " (used at uses.py:9)\n"
    )
    assert _cli.main(["protocols"]) == 1
    assert capsys.readouterr().out == expected
    assert _cli.main(["check", "--report-only"]) == 0
    assert expected in capsys.readouterr().out

    assert _cli.main(["protocols", "--protocol-mode", "structural"]) == 1
    result = capsys.readouterr().out
    assert expected in result
    assert "Other implicitly implements contracts.Closable\n" in result
    assert "Explicit implicitly implements" not in result
    assert "Indirect implicitly implements" not in result
    assert "Wrong implicitly implements contracts.Closable" not in result


def test_stdlib_coverage_and_real_protocols_only(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("numbers.py").write_text(
        dedent("""\
        from abc import ABC, abstractmethod
        from typing import SupportsInt as Integer
        import collections.abc as containers

        class IntLike:
            def __int__(self) -> int:
                return 1

        class IndexLike:
            def __index__(self) -> int:
                return 2

        class Shape(ABC):
            @abstractmethod
            def size(self) -> int: ...

        class SizedLike:
            def size(self) -> int:
                return 3

            def __len__(self) -> int:
                return 4

        def take(value: Integer) -> None:
            pass

        take(IntLike())
        shape: Shape = SizedLike()
        sized: containers.Sized = SizedLike()
        """),
        encoding="utf-8",
    )
    finding = (
        "numbers.py:5: IntLike implicitly implements typing.SupportsInt"
        " (used at numbers.py:27)\n"
    )
    assert _cli.main(["protocols", "numbers.py"]) == 1
    assert capsys.readouterr().out == finding
    structural = ["protocols", "--protocol-mode", "structural"]
    assert _cli.main(structural) == 1
    assert capsys.readouterr().out == finding
    assert _cli.main([*structural, "--protocol-stdlib", "all"]) == 1
    assert capsys.readouterr().out == (
        finding + "numbers.py:9: IndexLike implicitly implements typing.SupportsIndex\n"
    )
    assert _cli.main([*structural, "--protocol-stdlib", "none"]) == 0
    assert capsys.readouterr().out == ""


def test_relative_imports_ignored_files_and_explicit_file_scan(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    package = Path("src/package")
    package.mkdir(parents=True)
    (package / "__init__.py").touch()
    (package / "ports.py").write_text(
        "from typing import Protocol\n"
        "class Port(Protocol):\n"
        "    def sync(self) -> int: ...\n",
        encoding="utf-8",
    )
    (package / "writers.py").write_text(
        "from .ports import Port\n"
        "class Writer:\n"
        "    def sync(self) -> int: return 1\n"
        "target: Port = Writer()\n",
        encoding="utf-8",
    )
    expected = (
        "src/package/writers.py:2: Writer implicitly implements package.ports.Port"
        " (used at src/package/writers.py:4)\n"
    )
    assert _cli.main(["protocols", "src/package"]) == 1
    assert capsys.readouterr().out == expected
    assert _cli.main(["protocols", "src/package/writers.py"]) == 0
    assert capsys.readouterr().out == ""

    Path(".gitignore").write_text("ports.py\n", encoding="utf-8")
    assert _cli.main(["protocols"]) == 0
    assert capsys.readouterr().out == ""
    assert _cli.main(["protocols", "--no-respect-gitignore"]) == 1
    assert capsys.readouterr().out == expected


def test_generic_protocols_use_the_type_arguments_at_the_usage_site(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    monkeypatch.chdir(tmp_path)
    Path("sample.py").write_text(
        dedent("""\
        from io import Reader
        from typing import Protocol

        class Port[T](Protocol):
            value: T

        class Entry:
            value = "text"

        class TextReader:
            def read(self, size: int = -1, /) -> str:
                return "text"

        wrong_port: Port[bytes] = Entry()
        right_port: Port[str] = Entry()
        wrong_reader: Reader[bytes] = TextReader()
        right_reader: "Reader[str]" = TextReader()
        """),
        encoding="utf-8",
    )
    assert _cli.main(["protocols"]) == 1
    assert capsys.readouterr().out.splitlines() == [
        "sample.py:7: Entry implicitly implements sample.Port (used at sample.py:15)",
        "sample.py:10: TextReader implicitly implements io.Reader (used at sample.py:17)",
    ]
