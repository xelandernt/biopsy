# biopsy

`biopsy` is a Rust-backed Python package for checking Python code.

## Find similar and duplicate functions

Pass a directory or a single `.py` file as a positional argument. If you omit
it, Biopsy scans the current directory. Directories are scanned recursively.

```sh
uv run biopsy check src/
uv run biopsy similar src/ --min-similarity 95
uv run biopsy duplicates src/biopsy/_cli.py
uv run --project /path/to/biopsy biopsy check /path/to/another/project
```

If Biopsy is installed on your `PATH`, you can run `biopsy check src/` directly.

`check` runs all built-in checks. Its function similarity check also runs
directly as `similar`. Both default to **90%** and accept
`--min-similarity PERCENT` from 1 to 100. Use `duplicates` or
`--min-similarity 100` for exact structural duplicates.

Biopsy compares whole functions, methods, and nested functions across `.py` files.
It ignores formatting, comments, the function's own name, and consistent
renames of parameters and local variables. It keeps attributes, captured names,
and literal values in the comparison. Scores below 100% reflect how many
edits it takes to align the normalized syntax tokens relative to the larger
token count. The comparison tracks repeated uses of local bindings and
distinguishes syntax roles such as the lower and upper bounds of a slice.
Distinct implementations score below 100%, with scores rounded down to
two decimal places.

Each finding displays a score, with the path, definition line, and qualified
name of every occurrence. Exact duplicates appear in 100% groups. A match
below 100% compares two distinct implementations. If an implementation has
multiple exact copies, the report lists them together on the same side.
See [how Biopsy matches Python functions](docs/function-matching.md) for
normalization, scoring, candidate filtering, and performance trade-offs.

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

Exit status is `0` for a clean scan (including no Python files), `1` for findings,
and `2` for usage or scan errors. Errors go to stderr and take precedence over
duplicates, even when the check can report groups from the files it scanned.

The scanner targets Python source syntax through 3.14, independently of the
interpreter running it. It reports a scan error for constructs it cannot
resolve safely (such as lambdas in annotations) or source that exceeds its
nesting budget. It is not a substitute for CPython's compiler checks.

See the [exact-duplicate release-wheel measurements](docs/benchmarks/duplicate-python-functions.md)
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
GitHub Actions runs `just check` on pushes to `main` and pull requests targeting
`main`.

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
a development version. A source distribution carries its version and can build
a wheel without Git.

## Publish a release

1. Set up [PyPI Trusted Publishing](https://docs.pypi.org/trusted-publishers/adding-a-publisher/)
   for `biopsy`. If the project does not exist on PyPI yet, add a pending publisher.
   Use GitHub owner `xelandernt`, repository `biopsy`, workflow `release.yml`, and
   environment `pypi`. No PyPI API token is needed.
2. Publish a GitHub Release from the `main` commit you want to ship, using a tag
   that matches the package version (for example, `v0.1.0`). Pushing a tag alone
   does not publish to PyPI.

The release workflow builds one source distribution, builds and smoke-tests
wheels from it, and publishes only after all builds pass. It ships CPython
3.11–3.14 wheels for x86_64 and ARM64 on Linux (manylinux), macOS, and Windows.
On platforms without a matching wheel, installation from source requires Rust.

[MIT license](LICENSE).
