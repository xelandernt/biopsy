# biopsy

`biopsy` is a Rust-backed Python package for checking Python code.

## Find duplicate functions

Pass a directory or a single `.py` file as a positional argument. If you omit
it, Biopsy scans the current directory. Directories are scanned recursively.

```sh
uv run biopsy check src/
uv run biopsy check src/biopsy/_cli.py
uv run --project /path/to/biopsy biopsy check /path/to/another/project
```

If Biopsy is installed on your `PATH`, you can run `biopsy check src/` directly.

The check finds duplicate functions, methods, and nested functions across `.py`
files and reports each occurrence by path, definition line, and
qualified name. It ignores formatting, comments, the function's own name, and
consistent renames of parameters and local variables, but keeps differences such
as attributes, captured names, and literal values.
A match is a structural duplicate, not a proof of equivalent behavior.

Directory scans honor `.gitignore` by default, including rules in parent and
nested directories. Ignore rules stop at Git repository boundaries, including
linked worktrees and submodules. Biopsy does not need Git installed. An explicitly named
`.py` file is checked even if it is ignored. If you name a directory, Biopsy
starts there and applies ignore rules to its contents. Use
`--no-respect-gitignore` to include ignored files in a directory scan:

```sh
uv run biopsy check --no-respect-gitignore
```

The scan does not change source files or traverse symlinked files and
directories. It skips `.git`, `.hg`, `.svn`, `.venv`, `.nox`, `.tox`,
`__pycache__`, `.mypy_cache`, `.pytest_cache`, and `.ruff_cache` directories
during traversal even with `--no-respect-gitignore`. It does not read `.ignore`,
Git's global excludes, or `.git/info/exclude`. If an ignore pattern cannot be
matched safely, Biopsy reports a scan error rather than silently skipping files.

Exit status is `0` for a clean scan (including no Python files), `1` for duplicates,
and `2` for usage or scan errors. Errors go to stderr and take precedence over
duplicates, even when the check can report groups from the files it scanned.

The scanner targets Python source syntax through 3.14, independently of the
interpreter running it. It reports a scan error for constructs it cannot
resolve safely (such as lambdas in annotations) or source that exceeds its
nesting budget. It is not a substitute for CPython's compiler checks.

See the [release-wheel measurements](docs/benchmarks/duplicate-python-functions.md)
for the benchmark setup and results.

## Local development

Install [uv](https://docs.astral.sh/uv/), [Rust via rustup](https://rustup.rs/),
and [just](https://just.systems/man/en/).
`biopsy` supports CPython 3.11 and newer. Local development defaults to
CPython 3.14 (`.python-version`) and stable Rust with rustfmt and Clippy
(`rust-toolchain.toml`).

```sh
just install
just hooks
uv run --locked python -c "import biopsy"
```

uv installs the Python dev tools and builds the editable Rust extension through
setuptools-rust and PyO3. `just hooks` installs the prek Git hook, which runs
`just check` before a commit.

## Checks

```sh
just check  # Check and test Python and Rust without editing source files
just lint   # Apply Ruff and Clippy fixes, format, then run just check
just fmt    # Only format Python and Rust
just        # List available recipes
```

`cargo test` covers structural keys, name resolution, and grouping. Pytest
checks the installed extension and the command's reports and exit statuses.

## Build distributions

```sh
just build
```

The wheel and source distribution go in `dist/`. The wheel includes the Python
type stubs and `py.typed` marker. Native wheels are specific to the CPython
version and platform used to build them.

The Python package version comes from Git through `setuptools-scm`, the same
versioning engine used by `hatch-vcs`. A clean checkout at a tag such as `v0.1.0`
builds version `0.1.0`. Untagged checkouts (including before the first tag) get
a development version. Build releases from a clean checkout with Git tags
available. A source distribution carries its version and can build a wheel
without Git.

[MIT license](LICENSE).
