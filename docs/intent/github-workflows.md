# GitHub workflows

- Run the existing `just check` on pushes to `main` and pull requests targeting
  `main`, so maintainers get feedback before merging.
- When a tagged GitHub Release is published, publish a source distribution and
  CPython 3.11–3.14 wheels to PyPI so users can install without Rust.
- Provide native wheels for x86_64 and ARM64 on Linux, macOS, and Windows.
- Derive the package version from the Git tag and use PyPI Trusted Publishing
  without a stored API token.
- Out of scope: 32-bit x86, automatic tagging, and attaching distributions to
  GitHub Releases.
