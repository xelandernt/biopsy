# Quickstart

This example shows how Biopsy groups two functions with different names and
the same structure. The scan is shown with `uvx` first and pip as an alternative.

## Exact duplicate example

In `example.py`, both functions strip whitespace and convert their input to
lowercase.

```python
def normalize_tag(tag: str) -> str:
    return tag.strip().lower()


def normalize_category(category: str) -> str:
    return category.strip().lower()
```

=== "uvx"

    `uvx` runs Biopsy in an isolated tool environment.

    ```sh
    uvx biopsy check example.py
    ```

=== "pip"

    The pip example uses Biopsy installed in the current Python environment.

    ```sh
    python -m pip install biopsy
    biopsy check example.py
    ```

Both invocations produce the same finding.

``` { .text .no-copy }
Duplicate group 1 (100%, priority 1.00):
  example.py:1: normalize_tag
  example.py:5: normalize_category
```

The report lists each function's file, line, and name. The different function
and parameter names have no effect on the score.

## Scan behavior

The default `check` also reports oversized modules, high cognitive complexity,
and implicit protocol implementations. A clean scan exits with status `0`,
findings with `1`, and scan errors with `2`. With `--report-only`, findings
still appear and a successful scan exits with `0`.

The [CLI reference](cli.md) shows examples of individual findings and lists
the options for each check.

## Python and wheels

Biopsy requires CPython 3.11 or newer. An installation from source requires
Rust when no wheel matches the platform.
