# Architecture

## Whole-function similarity

The Rust scanner owns normalization, candidate selection, scoring, and
clustering. Clustering works on distinct structural keys and their verified
similarity scores. The scanner expands each group to source definitions at the
PyO3 boundary, and the Python CLI handles display and exit status.

Complete linkage is the default because it applies the configured cutoff to
every pair in a group. Connected components is available for reviewing broader
families linked by individual matches. Both produce disjoint groups.
[Project intent](docs/intent/function-similarity.md) · [Matching details](docs/function-matching.md)

Complete linkage keeps one pending merge per row. Merges only weaken or remove
scores, so stale priorities can be refreshed when they reach the front of the
queue. Sparse adjacency maps avoid allocating a full matrix for mostly unrelated
definitions. Dense scans switch to two-byte matrix entries.
