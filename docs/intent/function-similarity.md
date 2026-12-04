# Intent for whole-function similarity

- **Outcome** — Find structurally similar Python functions, methods, and nested
  functions with a built-in check that complements Ruff.
- **Commands** — `biopsy check [path]` runs all built-in checks.
  `biopsy similar [path]` runs whole-function similarity directly. Both
  default to 90% and accept an inclusive `--min-similarity` cutoff.
  `biopsy duplicates [path]` selects exact matches.
- **Success** — Every finding displays a score and the matching definitions.
  A 100% scan returns the same groups as the original
  [exact duplicate check](duplicate-python-functions.md). Near matches compare
  distinct implementations, so the exact match between two copies appears once.
- **Out of scope** — A separate block-matching check, custom rules, and
  proving behavioral equivalence.
