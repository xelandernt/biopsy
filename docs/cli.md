# CLI reference

Biopsy reports structural matches, size and complexity limits, and advisory
findings. The examples below show the Python source and the resulting reports.

```text
biopsy COMMAND [path] [options]
```

`biopsy --help` lists commands, and `biopsy COMMAND --help` lists the options
for one command. The equivalent `uvx` forms are `uvx biopsy --help` and
`uvx biopsy COMMAND --help`.

| Command | What it reports |
| --- | --- |
| [`check`](#options-for-all-scans) | Runs `similar`, `module-size`, `complexity`, and `protocols` in one scan. |
| [`similar`](#similarity-and-duplicates) | Groups structurally similar functions and methods. |
| [`duplicates`](#similarity-and-duplicates) | Groups exact structural duplicates at 100% similarity. |
| [`module-size`](#module-size-and-complexity) | Reports Python files above the counted-line limit. |
| [`complexity`](#module-size-and-complexity) | Reports functions above the cognitive complexity limit. |
| [`protocols`](#protocols) | Finds classes that satisfy a protocol without inheriting from it. |
| [`exceptions`](#advisory-checks) | Finds exception handlers that return the same empty literal as a normal path through the same `try` statement. |
| `loops` | Finds [HTTP and SQL operations that depend on a loop variable](loop-io.md). |
| `blocking` | Finds [blocking calls that async functions reach through synchronous helpers](async-blocking.md). |

## Options for all scans

| Argument or option | Behavior |
| --- | --- |
| `path` | A directory to scan recursively or one `.py` file. Defaults to the current directory. |
| `--respect-gitignore`, `--no-respect-gitignore` | Enable or disable `.gitignore` rules for directory scans. Enabled by default. An explicit file is checked even when ignored. |
| `--report-only` | Print findings and return success when the scan completes without errors. |

Biopsy reads Python syntax through 3.14 and skips symlinks during directory
scans. It does not import the scanned code.

## Similarity and duplicates

`check` and `similar` accept `--min-similarity PERCENT` from 1 to 100
(default 90) and `--clustering` for the grouping algorithm.
With `complete-linkage` (the default), each pair in a group meets the cutoff.
With `connected-components`, groups can include functions linked through a
chain of matches. `duplicates` reports exact structural matches.

The comparison ignores comments, formatting, and consistent renames of
parameters and local variables. It keeps attributes, captured names, and
literal values. The report lists each group's score and the locations and
qualified names of its members.

### Near match with different slice limits

Both functions in `titles.py` normalize whitespace and truncate the result
at different lengths.

```python
def preview_title(title: str) -> str:
    cleaned = " ".join(title.split())
    return cleaned[:40]


def card_title(title: str) -> str:
    cleaned = " ".join(title.split())
    return cleaned[:80]
```

```sh
uvx biopsy similar titles.py
```

``` { .text .no-copy }
Similar group 1 (97.72%, priority 1.95):
  titles.py:1: preview_title
  titles.py:6: card_title
```

The different slice limits lower the score to 97.72%. The pair does not
appear in the `duplicates` report.

## Module size and complexity

`check` and `module-size` accept `--max-module-lines LINES` (default 1,000).
The count excludes blank lines, comment-only lines, and lines containing only
a module, class, or function docstring. Findings show the line count and limit.

`check` and `complexity` accept `--max-complexity SCORE` (default 15).
Control-flow branches, nesting, and changes between Boolean operators add to
the score. Each named function, method, or nested helper is scored separately.
Findings show the function's score and limit. Both limits accept nonnegative
integers and report values strictly above the limit.

### Module above its line limit

`labels.py` has three counted lines.

```python
def label(item_id: int) -> str:
    prefix = "item"
    return f"{prefix}-{item_id}"
```

```sh
uvx biopsy module-size labels.py --max-module-lines 2
```

``` { .text .no-copy }
labels.py: module has 3 lines (limit 2)
```

### Complexity from nested branches

In `ranges.py`, a loop contains one condition inside another.

```python
def count_in_range(values: list[int], upper_limit: int) -> int:
    count = 0
    for value in values:
        if value > 0:
            if value <= upper_limit:
                count += 1
    return count
```

```sh
uvx biopsy complexity ranges.py --max-complexity 5
```

``` { .text .no-copy }
ranges.py:1: count_in_range has cognitive complexity 6 (limit 5)
```

The loop adds 1, the first `if` adds 2, and the most deeply nested `if` adds 3.

## Protocols

The `check` and `protocols` commands accept `--protocol-mode usage` (the default)
or `--protocol-mode structural`. Usage mode requires a site that ties a class
to a protocol, such as a typed return. Structural mode can report a match
based on members and method signatures alone. A finding identifies the class
and protocol, with a usage location when available.

`--protocol-stdlib referenced` (the default) considers referenced
standard-library protocols, `all` considers the whole built-in catalog, and
`none` omits that catalog. All three consider protocols defined in the scanned
files.

### Protocol satisfied by a class

In `notifications.py`, `ConsoleNotifier` has the method signature required
by `Notifier`. The annotated assignment connects the class to the protocol.

```python
from typing import Protocol


class Notifier(Protocol):
    def send(self, message: str) -> None: ...


class ConsoleNotifier:
    def send(self, message: str) -> None:
        print(message)


notifier: Notifier = ConsoleNotifier()
```

```sh
uvx biopsy protocols notifications.py
```

``` { .text .no-copy }
notifications.py:8: ConsoleNotifier implicitly implements notifications.Notifier (used at notifications.py:13)
```

## Advisory checks

`exceptions` reports the locations of both returns. `loops` identifies the loop
variable, the operation that uses it, and the relevant source locations.
`blocking` identifies the async function, the helpers it goes through, and the
blocking call. All three are separate from the default `check`.

### Same empty return on normal and exception paths

In `parse_ids.py`, the function returns an empty list for empty input and
when a value fails to parse.

```python
def parse_ids(values: list[str]) -> list[int]:
    try:
        if not values:
            return []
        return [int(value) for value in values]
    except ValueError:
        return []
```

```sh
uvx biopsy exceptions parse_ids.py
```

``` { .text .no-copy }
parse_ids.py:7: except ValueError returns [], which is also returned on a normal path (see parse_ids.py:4)
```

The advisory finding exits with status `0`. The
[loop I/O examples](loop-io.md#examples) and the
[blocking call example](async-blocking.md#example) show the other advisory
checks.

## Exit status

| Status | Meaning |
| --- | --- |
| `0` | The scan completed with no findings, or findings were advisory or run with `--report-only`. |
| `1` | The scan completed with findings from `check`, `similar`, `duplicates`, `module-size`, `complexity`, or `protocols`. |
| `2` | A usage or scan error occurred. Errors go to stderr and take precedence over findings. |
