# Intent: Detect duplicate Python functions

- **Outcome:** `uv run biopsy check [path]` scans a `.py` file or recursively scans a directory for duplicate Python implementations. The current directory is the default. Directory scans honor `.gitignore` unless `--no-respect-gitignore` is passed; explicitly named files are checked regardless.
- **User:** Python developers who want to catch copied logic locally or in CI.
- **Why now:** The package scaffold is in place; duplicate detection is its first check.
- **Success:** The check compares module-level functions, class methods, and nested functions across files. It reports duplicate groups with file paths and line numbers and exits nonzero when it finds any.
- **Matching rule:** Ignore formatting, comments, the function’s own name, and consistent renames of parameters and local variables. Attributes, globals, captured names, literals, and control flow remain significant. For example, `return x.total` can match `return y.total` when `x` and `y` are corresponding parameters, but not `return y.price`.
- **Out of scope:** Automatically refactoring code or proving that differently written implementations behave the same, such as `x * 2` and `x + x`.
