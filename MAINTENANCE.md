# Repository maintenance

## Documentation

Run `just docs` to serve the site at `http://localhost:8000`. Zensical loads
the public pages from `docs/` using `mkdocs.yml`.

GitHub Pages uses GitHub Actions as its publishing source. The
`github-pages` environment allows version tags matching `[0-9]*` or
`v[0-9]*`. The first eligible release is the first stable GitHub Release
whose tag contains the documentation workflow.

The loop I/O registry lives in [`src/loop_io/apis.rs`](src/loop_io/apis.rs).
When adding a signature, update the [supported API table](docs/loop-io.md)
and add a triggering example and a nearby example that should produce no
finding. A Rust test compares the table with the registry.

The calls that `blocking` recognizes live in
[`src/async_blocking.rs`](src/async_blocking.rs). A Rust test compares them with
the [table of recognized calls](docs/async-blocking.md). Only add calls that
Ruff's `ASYNC` rules report when an async function makes them directly, because
Biopsy leaves those findings to Ruff.

## Cargo autofix in SHA-256 Git checkouts

`just lint` runs `cargo clippy --fix`. Cargo checks for a version control
repository before applying fixes. Its libgit2 build rejects SHA-256 Git
repositories and Cargo reports `no VCS found for this package`. Run
`git rev-parse --show-object-format` to see which format the checkout uses.

The justfile passes `--allow-no-vcs` to Clippy autofix when Git reports `sha256`.
This bypasses Cargo's version control check for those checkouts. `just check`
runs lint checks and tests without applying fixes.

Cargo's SHA-256 support is tracked in [issue #14942] and [draft PR #16939].
Rust 1.100.1 still has this limitation. Remove the workaround once the project's
supported Cargo toolchain detects SHA-256 checkouts during autofix.

[issue #14942]: https://github.com/rust-lang/cargo/issues/14942
[draft PR #16939]: https://github.com/rust-lang/cargo/pull/16939
