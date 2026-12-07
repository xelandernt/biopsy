# Architecture

## Documentation publishing

Zensical builds the public guide and CLI reference from `docs/`. The
documentation workflow checks out each stable GitHub Release, and the
Zensical-compatible Mike fork stores its rendered site and the version
selector's index on `gh-pages`. The branch is a build archive. GitHub Pages
serves the assembled Actions artifact containing every archived version.
The homepage opens the highest published documentation version.

Zensical's `llmstxt` plugin generates an index, Markdown pages, and a
combined text export for each release. The artifact also includes the
highest version's `llms.txt` and `llms-full.txt` at the site root.

The site uses Zensical's built-in theme controls for system, light, and dark
appearance, navigation, and copying examples or pages. The
`meta-descriptions` plugin generates page descriptions from introductory
paragraphs, and `minify` reduces the generated HTML.

## Whole-function similarity

The Rust scanner owns normalization, candidate selection, scoring, and
clustering. Clustering works on distinct structural keys and their verified
similarity scores. The scanner expands each group to source definitions at the
PyO3 boundary, and the Python CLI handles display and exit status.
The scanner counts body statements on the parsed syntax tree. The CLI
combines the smallest count in each group with its similarity to rank the
report.

Complete linkage is the default because it applies the configured cutoff to
every pair in a group. Connected components is available for reviewing broader
families linked by individual matches. Both produce disjoint groups.
[Project intent](docs/intent/function-similarity.md) · [Matching details](docs/function-matching.md)

Complete linkage keeps one pending merge per row. Merges only weaken or remove
scores, so stale priorities can be refreshed when they reach the front of the
queue. Sparse adjacency maps avoid allocating a full matrix for mostly unrelated
definitions. Dense scans switch to two-byte matrix entries.
