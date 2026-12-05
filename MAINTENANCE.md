# Repository maintenance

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
