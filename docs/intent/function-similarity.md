# Intent for whole-function similarity

- **Outcome** — Find structurally similar Python functions, methods, and nested
  functions with a built-in check that complements Ruff.
- **Commands** — `biopsy check [path]` runs all built-in checks.
  `biopsy similar [path]` runs whole-function similarity directly. Both
  default to 90% and accept an inclusive `--min-similarity` cutoff.
  Both accept `--clustering` to select `complete-linkage` (the default) or
  `connected-components`.
  `biopsy duplicates [path]` selects exact matches.
- **Success** — Each finding displays a similarity score, a priority score,
  and at least two matching definitions. Findings are sorted by descending
  priority. Each definition appears in at most one group, and exact copies
  stay together. With complete linkage, every pair in a group meets the cutoff.
  Connected components allow members to match through a chain of qualifying
  links. A 100% scan reports [exact duplicate groups](duplicate-python-functions.md).
- **Out of scope** — A separate block-matching check, custom rules, and
  proving behavioral equivalence.
