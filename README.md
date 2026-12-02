# biopsy

`biopsy` is a Rust-backed Python package for checking Python code. The native
extension is importable, but there are no checks or public functions yet.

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

`cargo test` compiles the Rust test target; the Python smoke test verifies that
`import biopsy` loads the compiled extension.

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
