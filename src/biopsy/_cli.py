"""Command-line interface for Biopsy."""

import argparse
import stat
import sys
import tokenize
from codecs import BOM_UTF8
from collections.abc import Sequence
from io import TextIOWrapper
from pathlib import Path
from typing import Never, TextIO

_NON_ASCII_TO_QUESTION_MARK = bytes.maketrans(bytes(range(128, 256)), b"?" * 128)
_DEFAULT_MIN_SIMILARITY = 90
_DEFAULT_MAX_MODULE_LINES = 1000
_DEFAULT_MAX_COMPLEXITY = 15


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


def _module_identity(path: Path, root: Path) -> tuple[str, bool]:
    relative = path.relative_to(root)
    is_package = path.name == "__init__.py"
    parts = relative.parts[:-1]
    if parts[:1] == ("src",) and not (root / "src" / "__init__.py").is_file():
        parts = parts[1:]
    if not is_package:
        parts = (*parts, path.stem)
    return _display_path(".".join(parts)), is_package


def _check(
    target: Path,
    respect_gitignore: bool,
    *,
    min_similarity: int | None,
    max_module_lines: int | None,
    max_complexity: int | None,
    report_only: bool,
    protocol_mode: str | None,
    protocol_stdlib: str,
    review: str | None,
) -> int:
    from ._native import ScanSession, discover_python_files

    session = ScanSession(
        100 if min_similarity is None else min_similarity, review=review
    )
    unescaped_paths: dict[str, str] = {}
    had_error = False
    had_findings = False

    def report(display_path: str, message: str, line: int | None = None) -> None:
        nonlocal had_error
        had_error = True
        location = f"{display_path}:{line}" if line is not None else display_path
        print(
            _for_stream(f"{location}: {_visible(message)}", sys.stderr), file=sys.stderr
        )

    def report_io(path: Path, exc: OSError) -> None:
        report(_display_path(path.as_posix()), exc.strerror or str(exc))

    try:
        mode = target.lstat().st_mode
    except OSError as exc:
        report_io(target, exc)
        return 2
    if stat.S_ISDIR(mode):
        discovered = discover_python_files(target, respect_gitignore)
    elif stat.S_ISREG(mode) and target.name.endswith(".py"):
        discovered = [(str(target), None)]
    else:
        message = (
            "cannot scan a symlink"
            if stat.S_ISLNK(mode)
            else "expected a directory or a .py file"
        )
        report(_display_path(target.as_posix()), message)
        return 2

    module_root = target if stat.S_ISDIR(mode) else target.parent
    index_modules = protocol_mode is not None or review == "loop-io"
    if index_modules:
        module_root = module_root.absolute()
        while (
            module_root != module_root.parent
            and (module_root / "__init__.py").is_file()
        ):
            module_root = module_root.parent

    for raw_path, error in discovered:
        path = Path(raw_path)
        spelling = path.as_posix()
        display = _display_path(spelling)
        if error is not None:
            report(display, error)
            continue
        if display != spelling:
            unescaped_paths[display] = spelling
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
            diagnostics, module_lines, complexities = session.check_file(
                display,
                source,
                min_similarity is not None,
                max_module_lines is not None,
                max_complexity is not None,
                _module_identity(path.absolute(), module_root)
                if index_modules
                else None,
            )
        except UnicodeError as exc:
            # Some codecs can decode lone surrogates, which Rust strings cannot carry.
            report(display, str(exc))
            continue
        for line, message in diagnostics:
            report(display, message, line)

        if (
            max_module_lines is not None
            and module_lines is not None
            and module_lines > max_module_lines
        ):
            had_findings = True
            print(
                _for_stream(
                    f"{display}: module has {module_lines} lines (limit {max_module_lines})",
                    sys.stdout,
                )
            )

        if max_complexity is not None:
            for line, name, score in complexities:
                if score > max_complexity:
                    had_findings = True
                    print(
                        _for_stream(
                            f"{display}:{line}: {_visible(name)} has cognitive "
                            f"complexity {score} (limit {max_complexity})",
                            sys.stdout,
                        )
                    )

    if protocol_mode is not None:
        for path, line, name, protocol, usage in session.protocol_findings(
            protocol_mode == "structural", protocol_stdlib
        ):
            had_findings = True
            message = (
                f"{path}:{line}: {_visible(name)} implicitly implements "
                f"{_visible(protocol)}"
            )
            if usage is not None:
                usage_path, usage_line = usage
                message += f" (used at {usage_path}:{usage_line})"
            print(_for_stream(message, sys.stdout))

    if review is not None:
        for (path, line), message, (
            related_path,
            related_line,
        ) in session.review_findings():
            print(
                _for_stream(
                    f"{path}:{line}: {_visible(message)} (see {related_path}:{related_line})",
                    sys.stdout,
                )
            )
        return 2 if had_error else 0

    def occurrence_key(item: tuple[str, int, str]) -> tuple[str, int, str]:
        display, line, name = item
        return unescaped_paths.get(display, display), line, name

    def format_occurrence(item: tuple[str, int, str]) -> str:
        display, line, name = item
        return _for_stream(f"  {display}:{line}: {_visible(name)}\n", sys.stdout)

    groups = [sorted(group, key=occurrence_key) for group in session.groups()]
    groups.sort(key=lambda group: occurrence_key(group[0]))
    for number, group in enumerate(groups, 1):
        print(f"Duplicate group {number} (100%):")
        sys.stdout.writelines(map(format_occurrence, group))

    candidates, search = session.similarity_search()
    locations = []
    for candidate in candidates:
        candidate.sort(key=occurrence_key)
        lines = "".join(map(format_occurrence, candidate))
        locations.append((occurrence_key(candidate[0]), lines, len(candidate) > 1))

    similar_count = 0
    while (batch := search.next_batch()) is not None:
        output = []
        for score, left, right in batch:
            first, second = locations[left], locations[right]
            if first[0] > second[0]:
                first, second = second, first
            similar_count += 1
            output.append(
                f"Similar functions {similar_count} ({score // 100}.{score % 100:02d}%):\n"
            )
            output.append(first[1])
            if first[2] or second[2]:
                output.append("  matches\n")
            output.append(second[1])
        sys.stdout.writelines(output)

    if had_error:
        return 2
    return int(not report_only and bool(had_findings or groups or similar_count))


def _percentage(value: str) -> int:
    try:
        percentage = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("expected an integer from 1 to 100") from exc
    if not 1 <= percentage <= 100:
        raise argparse.ArgumentTypeError("expected an integer from 1 to 100")
    return percentage


def _nonnegative_integer(value: str) -> int:
    try:
        number = int(value)
    except ValueError as exc:
        raise argparse.ArgumentTypeError("expected a nonnegative integer") from exc
    if number < 0:
        raise argparse.ArgumentTypeError("expected a nonnegative integer")
    return number


def main(argv: Sequence[str] | None = None) -> int:
    parser = _ArgumentParser(prog="biopsy", description="Check Python code.")
    commands = parser.add_subparsers(dest="command", required=True)
    for command, help_text in (
        ("check", "run all built-in checks"),
        ("similar", "find similar Python functions"),
        ("duplicates", "find exact structural duplicates"),
        ("module-size", "find oversized Python modules"),
        ("complexity", "find functions with high cognitive complexity"),
        ("protocols", "find implicit protocol implementations"),
        (
            "exception-fallback",
            "find shared empty returns on exception and normal paths",
        ),
        ("loop-io", "find per-item database or HTTP calls in loops"),
    ):
        scan = commands.add_parser(command, help=help_text, allow_abbrev=False)
        scan.add_argument(
            "path",
            type=Path,
            nargs="?",
            default=Path("."),
            help="directory or .py file to scan (default: current directory)",
        )
        scan.add_argument(
            "--respect-gitignore",
            action=argparse.BooleanOptionalAction,
            default=True,
            help="apply .gitignore rules during directory scans (default: enabled)",
        )
        scan.add_argument(
            "--report-only",
            action="store_true",
            help="report findings without failing the command",
        )
        scan.set_defaults(
            min_similarity=None,
            max_module_lines=None,
            max_complexity=None,
            protocol_mode=None,
            protocol_stdlib="referenced",
        )
        if command == "duplicates":
            scan.set_defaults(min_similarity=100)
        elif command in {"check", "similar"}:
            scan.add_argument(
                "--min-similarity",
                metavar="PERCENT",
                type=_percentage,
                default=_DEFAULT_MIN_SIMILARITY,
                help="minimum similarity from 1 to 100 (default: %(default)s)",
            )
        if command in {"check", "module-size"}:
            scan.add_argument(
                "--max-module-lines",
                metavar="LINES",
                type=_nonnegative_integer,
                default=_DEFAULT_MAX_MODULE_LINES,
                help="maximum counted lines per module (default: %(default)s)",
            )
        if command in {"check", "complexity"}:
            scan.add_argument(
                "--max-complexity",
                metavar="SCORE",
                type=_nonnegative_integer,
                default=_DEFAULT_MAX_COMPLEXITY,
                help="maximum cognitive complexity per function (default: %(default)s)",
            )
        if command in {"check", "protocols"}:
            scan.add_argument(
                "--protocol-mode",
                choices=("usage", "structural"),
                default="usage",
                help="evidence required for protocol findings (default: %(default)s)",
            )
            scan.add_argument(
                "--protocol-stdlib",
                choices=("none", "referenced", "all"),
                default="referenced",
                help="standard-library protocol coverage (default: %(default)s)",
            )
    args = parser.parse_args(argv)
    return _check(
        args.path,
        args.respect_gitignore,
        min_similarity=args.min_similarity,
        max_module_lines=args.max_module_lines,
        max_complexity=args.max_complexity,
        report_only=args.report_only,
        protocol_mode=args.protocol_mode,
        protocol_stdlib=args.protocol_stdlib,
        review=args.command
        if args.command in {"exception-fallback", "loop-io"}
        else None,
    )


if __name__ == "__main__":
    sys.exit(main())
