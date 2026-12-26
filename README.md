# biopsy

`biopsy` is a Rust-backed Python package for checking Python code.

See the [Biopsy documentation](https://xelandernt.github.io/biopsy/) for
installation, a quickstart, and the CLI reference.

## Run checks

Pass a directory or a single `.py` file as a positional argument. If you omit
it, Biopsy scans the current directory. Directories are scanned recursively.

```sh
uv run biopsy check src/
uv run biopsy similar src/ --min-similarity 95
uv run biopsy similar src/ --clustering connected-components
uv run biopsy duplicates src/biopsy/_cli.py
uv run biopsy module-size src/ --max-module-lines 800
uv run biopsy complexity src/ --max-complexity 12
uv run biopsy protocols src/
uv run biopsy exceptions src/
uv run biopsy loops src/
uv run biopsy blocking src/
uv run biopsy check src/ --report-only
uv run --project /path/to/biopsy biopsy check /path/to/another/project
```

If Biopsy is installed on your `PATH`, you can run `biopsy check src/` directly.

`check` runs similarity, module size, cognitive complexity, and protocol checks. Use
`--min-similarity`, `--max-module-lines`, and `--max-complexity` to override
their limits.

## Review exception fallbacks

`exceptions` reports a handler that explicitly returns the same empty
literal as a normal path through its `try` statement. It prints both return
locations. Use this advisory command separately from `check`. Findings exit
0 and scan errors exit 2. See the [matching rules](docs/intent/exception-fallback.md).

## Review I/O inside loops

`loops` traces loop variables into supported HTTP requests and SQL execution
calls. Use it as a separate advisory command. See the [supported APIs and
examples](docs/loop-io.md).

## Review blocking calls in async functions

`blocking` reports async functions that reach a blocking call, such as
`requests.get()` or `subprocess.run()`, through synchronous helpers. Ruff's
`ASYNC` rules cover the calls an async function makes directly. Use it as a
separate advisory command. See the [recognized calls and an
example](docs/async-blocking.md).

## Find similar and duplicate functions

The function similarity check also runs directly as `similar`. Both
`check` and `similar` default to **90%** and accept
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

Each group lists two or more definitions with their paths, line numbers, and
qualified names. Each definition appears in at most one group. Exact copies
stay together, including when their group contains near matches.

- `--clustering complete-linkage` (default) requires every pair in a group
  to meet the cutoff. The report shows the lowest pair score.
- `--clustering connected-components` groups definitions linked by qualifying
  matches. Two definitions can be in the same group through a chain of matches
  even if their own score is below the cutoff. The report shows the weakest
  qualifying link.

Groups consisting entirely of exact copies show 100%. Findings are sorted by
priority, calculated by multiplying the smallest statement count in the group
by its similarity as a fraction. Short matches still appear in the report.
For details, see
[how Biopsy matches Python functions](docs/function-matching.md).

## Check module size and cognitive complexity

`module-size` reports `.py` files above **1,000 counted lines** by default.
It excludes blank lines, comment-only lines, and lines containing only a
module, class, or function docstring. Code with an inline comment counts, as
do nonblank lines in multiline strings used as data.

`complexity` reports scores above **15** by default. Each named function
starts at zero and is scored from its own body, including async functions,
methods, and nested helpers. A nested helper contributes to its own score.

| Syntax | Score |
| --- | --- |
| `if`, `for`, `async for`, `while`, `match`, `except`, `except*`, conditional expression | **1 + current nesting depth** |
| `elif` and `else` on an `if`, loop, or `try` | **1**, regardless of depth |
| Boolean expressions | **1** for each consecutive run of `and` or `or` in source order. For example, `a and b and c` adds 1 and `a and b or c` adds 2. |
| `try`, `finally`, `with`, `async with`, calls, and ordinary early exits | **0** for the constructs themselves |

Bodies of branches, loops, and handlers increase nesting by one level. A `match` counts once
and increases nesting for case guards and bodies. Cases and guards add no
points of their own. Conditional expressions increase nesting for their
subexpressions, and lambdas increase nesting for their bodies. Comprehension
clauses add neither points nor nesting, though expressions inside them
are scored normally. Recursive calls carry the same score as other calls.
These rules are based on the
[Cognitive Complexity white paper](https://www.sonarsource.com/docs/CognitiveComplexity.pdf).

## Find implicit protocol implementations

`protocols` reports a class that satisfies a protocol without inheriting from
it. By default, it requires a usage site that connects the class to the protocol,
such as a typed return, annotated assignment, or argument to a function whose
parameter is annotated with the protocol. Findings include the class location,
protocol name, and a usage location when available.

```sh
uv run biopsy protocols src/
uv run biopsy protocols src/ --protocol-mode structural
uv run biopsy protocols src/ --protocol-mode structural --protocol-stdlib all
```

Structural mode also reports matches based on class members and method
signatures alone. Both modes consider protocols defined in the scanned files.
Set `--protocol-stdlib` to `referenced` (the default), `all`, or `none`.
The standard-library catalog includes `typing.Supports*`, `io.Reader`,
and `io.Writer`. The `check` command accepts the same options.

Biopsy resolves imports within the selected files and uses static source
analysis. Dynamic bindings, external project dependencies, and some type
relationships can fall outside this check's analysis. The check leaves source files untouched.

## File selection and exit status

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

Exit status is `0` for a clean scan (including no Python files) and `2` for
usage or scan errors. Findings from `exceptions`, `loops`, and `blocking` exit
`0`. Other findings exit `1` by default. Any scan command accepts
`--report-only` to print findings and exit `0` after a successful scan. Errors
go to stderr and take precedence over findings.

The scanner targets Python source syntax through 3.14, independently of the
interpreter running it. It reports a scan error for source whose syntax tree is
more than 256 levels deep. The similarity check also reports errors for
constructs it cannot resolve safely, such as lambdas in annotations. It is not a
substitute for CPython's compiler checks.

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
