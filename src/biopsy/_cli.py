"""Command-line interface for Biopsy."""

import argparse
import os
import sys
import tokenize
from codecs import BOM_UTF8
from collections.abc import Callable, Iterator, Sequence
from io import TextIOWrapper
from pathlib import Path
from typing import Never, TextIO

_NON_ASCII_TO_QUESTION_MARK = bytes.maketrans(bytes(range(128, 256)), b"?" * 128)
_EXCLUDED_DIRS = frozenset(
    {
        ".git",
        ".hg",
        ".svn",
        ".venv",
        ".nox",
        ".tox",
        "__pycache__",
        ".mypy_cache",
        ".pytest_cache",
        ".ruff_cache",
    }
)


def _visible(text: str) -> str:
    return "".join(char if char.isprintable() else ascii(char)[1:-1] for char in text)


def _display_path(path: str) -> str:
    # Escape literal backslashes first so surrogate and control escapes are unique.
    return _visible(path.replace("\\", "\\\\"))


def _for_stream(text: str, stream: TextIO) -> str:
    if stream.encoding:
        return text.encode(stream.encoding, errors="backslashreplace").decode(
            stream.encoding
        )
    return text


class _ArgumentParser(argparse.ArgumentParser):
    def error(self, message: str) -> Never:
        super().error(_for_stream(_visible(message), sys.stderr))


def _python_files(on_error: Callable[[Path, OSError], None]) -> Iterator[Path]:
    pending = [Path(".")]
    while pending:
        directory = pending.pop()
        try:
            with os.scandir(directory) as scan:
                entries = sorted(scan, key=lambda entry: entry.name)
        except OSError as exc:
            on_error(directory, exc)
            continue

        subdirs = []
        for entry in entries:
            path = Path(entry.path)
            try:
                if entry.is_dir(follow_symlinks=False):
                    if entry.name not in _EXCLUDED_DIRS:
                        subdirs.append(path)
                elif entry.name.endswith(".py") and entry.is_file(
                    follow_symlinks=False
                ):
                    yield path
            except OSError as exc:
                on_error(path, exc)
        pending.extend(reversed(subdirs))


class _SourceHeader(TextIOWrapper):
    def readline_bytes(self) -> bytes:
        return self.readline().encode("latin-1")

    def readline_ascii_probe(self) -> bytes:
        # The cookie grammar is ASCII. Use a non-cookie character in place of
        # each high byte, but leave a leading BOM recognizable.
        line = self.readline_bytes()
        bom = BOM_UTF8 if line.startswith(BOM_UTF8) else b""
        return bom + line[len(bom) :].translate(_NON_ASCII_TO_QUESTION_MARK)

    def detect_encoding(self) -> str:
        try:
            return tokenize.detect_encoding(self.readline_bytes)[0]
        except SyntaxError as exc:
            # Older tokenize decodes the header as UTF-8 before looking for a
            # cookie. Retry a decoding failure, not a cookie or BOM error.
            if not isinstance(exc.__context__, UnicodeDecodeError):
                raise
            self.seek(0)
            return tokenize.detect_encoding(self.readline_ascii_probe)[0]


def _read_source(path: Path) -> str:
    with path.open("rb") as buffer:
        # Latin-1 preserves every byte while universal newlines recognize bare CR.
        # Keep the original terminators for tokenize's cookie check.
        header = _SourceHeader(buffer, encoding="latin-1", newline="")
        try:
            encoding = header.detect_encoding()
        finally:
            header.detach()
        # Decode and validate the original bytes, not the probe lines.
        buffer.seek(0)
        with TextIOWrapper(buffer, encoding=encoding) as file:
            return file.read()


def _check() -> int:
    from ._native import ScanSession

    session = ScanSession()
    unescaped_paths: dict[str, str] = {}
    had_error = False

    def report(display_path: str, message: str, line: int | None = None) -> None:
        nonlocal had_error
        had_error = True
        location = f"{display_path}:{line}" if line is not None else display_path
        print(
            _for_stream(f"{location}: {_visible(message)}", sys.stderr), file=sys.stderr
        )

    def report_io(path: Path, exc: OSError) -> None:
        report(_display_path(path.as_posix()), exc.strerror or str(exc))

    for path in _python_files(report_io):
        relative = path.as_posix()
        display = _display_path(relative)
        if display != relative:
            unescaped_paths[display] = relative
        try:
            source = _read_source(path)
        except OSError as exc:
            report_io(path, exc)
            continue
        except (SyntaxError, UnicodeError, LookupError) as exc:
            report(
                display, str(exc), exc.lineno if isinstance(exc, SyntaxError) else None
            )
            continue

        try:
            diagnostics = session.add_file(display, source)
        except UnicodeError as exc:
            # Some codecs can decode lone surrogates, which Rust strings cannot carry.
            report(display, str(exc))
            continue
        for line, message in diagnostics:
            report(display, message, line)

    def occurrence_key(item: tuple[str, int, str]) -> tuple[str, int, str]:
        display, line, name = item
        return unescaped_paths.get(display, display), line, name

    groups = [sorted(group, key=occurrence_key) for group in session.groups()]
    groups.sort(key=lambda group: occurrence_key(group[0]))
    for number, group in enumerate(groups, 1):
        print(f"Duplicate group {number}:")
        for display, line, name in group:
            print(_for_stream(f"  {display}:{line}: {_visible(name)}", sys.stdout))

    if had_error:
        return 2
    return 1 if groups else 0


def main(argv: Sequence[str] | None = None) -> int:
    parser = _ArgumentParser(prog="biopsy", description="Check Python code.")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser(
        "check",
        help="find duplicate Python functions under the current directory",
        allow_abbrev=False,
    )
    parser.parse_args(argv)
    return _check()


if __name__ == "__main__":
    sys.exit(main())
