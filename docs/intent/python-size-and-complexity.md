# Intent for Python module size and cognitive complexity

- **Outcome** — Add `biopsy module-size` and `biopsy complexity` and run both
  under `biopsy check`.
- **Module size** — Flag a `.py` file above 1,000 counted lines by default.
  Exclude blank lines, comment-only lines, and docstring-only lines. Count
  code with inline comments and nonblank lines in multiline data strings.
- **Complexity** — Flag scores above 15 by default. Score each named function
  independently, including async functions, class methods, and nested helpers.
  Document Biopsy's own scoring rules for Python syntax.
- **Configuration** — Accept custom limits on the command line. Findings
  normally exit 1. Command-wide `--report-only` prints the same findings
  and exits 0 after a successful scan. Scan and usage errors exit 2.
- **Success** — Developers can run either check locally or both in CI. Each
  finding shows its location, measured value, and limit. Complexity findings
  include the qualified function name.
- **First-version scope** — Static diagnostics with syntax-based scoring.
  Function calls contribute zero points, including recursive calls.
