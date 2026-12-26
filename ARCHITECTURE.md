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

## Nesting limit

The scanner's visitors, and the code that frees a syntax tree, recurse once or
more for each level. A deep enough tree would overflow the stack and end the
process. All scanned code therefore goes through `src/parse.rs`, which accepts
trees of up to 256 levels. The deepest of 12,878 files from ten open-source
projects, the standard library, and installed packages has 41.

The limit applies to the finished tree, because token counts also reject long
flat code such as a list of a thousand calls. A tree over the limit is leaked,
because freeing it is what overflows.

Ruff's parser can overflow before there is a tree to measure. A token estimate
with twice the limit rejects most such source first. It can also reject a single
flat expression with more than 512 operators. Some malformed files with
thousands of repetitions still overflow Ruff's parser, in Ruff's own command as
well.
