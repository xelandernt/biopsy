# How Biopsy matches Python functions

Biopsy compares whole function definitions. `biopsy duplicates` and
`biopsy similar --min-similarity 100` report exact structural duplicates.
`biopsy similar` and `biopsy check` also report near matches at their default
90% cutoff.

| Stage | Exact duplicates | Near matches |
| --- | --- | --- |
| Input | Scope-normalized Python syntax tree | Same tree |
| Representation | Canonical byte key | Ordered sequence of syntax tokens |
| Matching | Full-key equality in a hash map | Length and token filters, then bounded Levenshtein distance |
| Report | One 100% group per repeated key | Disjoint groups of two or more definitions |

## Parsing and binding resolution

The scanner parses each file once with Ruff's Rust parser, targeting Python
3.14 syntax. It builds a module-wide scope index before collecting functions,
including async functions, methods, and nested definitions. Each function is
normalized as a separate candidate, using that scope index to tell which
occurrences refer to the same binding.

The encoder ignores formatting, comments, and the candidate's declared name.
It preserves the function header, decorators, body, and observable values such
as literals and keyword argument labels. Bindings inside the candidate receive
canonical identifiers. References to bindings outside the candidate retain
their names, as do attributes. The same nested function can be compared on its
own and as part of its enclosing function. A reference captured from the outer
function is external when comparing the nested function on its own.

Files with parser errors contribute diagnostics. A scope-normalization error
excludes the affected candidate. The scanner can still report matches from
successful candidates, and scan errors take precedence in the exit status.
[Scanner](../src/scan.rs) · [Scope index](../src/scope.rs) · [Binding rewrite](../src/scope/rewrite.rs)

## Exact duplicates

The encoder serializes the normalized tree using typed field slots, variant
tags, and explicit framing for variable-length values and optional fields.
The scanner stores one canonical byte key per distinct implementation and
associates every source location with its key. The hash map uses hashes for
lookup and compares full keys for equality, so colliding hashes still produce
separate groups.

For example, `def f(a, b): return a + a` matches
`def g(x, y): return x + x`. Changing the second return expression to
`x + y` changes the binding pattern and the exact key. An exact-only scan
skips token generation and pairwise search. [Encoder](../src/key.rs) · [Field schema](../src/key/schema.rs)

## Near matches

At cutoffs below 100%, the encoder also emits a compact stream of tokens for
syntax variants and values, including the roles of populated fields. For example,
the lower and upper bounds in slice syntax have distinct roles. Each literal
value is represented atomically. The compact stream omits empty metadata such
as absent optional fields.

For ordinary local and type-parameter bindings, tokens record the distance to
the preceding occurrence of the same binding, counting only encoded binding
occurrences. A first occurrence gets zero. For example, the binding sequence
`a, b, a` yields distances `0, 0, 2`, while `a, b, b` yields `0, 0, 1`.
Adding a local binding can change distances that span the edit. The remaining
uses avoid the cascade of changes that would result from comparing declaration
numbers. [Encoder](../src/key.rs) · [Baker's previous-occurrence encoding](https://doi.org/10.1006/jcss.1996.0003)

For two distinct exact keys, let `L` be the larger token count and `d` the
minimum number of token insertions, deletions, and substitutions required to
align the streams. Each operation costs one.

```text
allowed edits = floor(L × (100 − cutoff) / 100)
reported score = floor(10,000 × (L − max(d, 1)) / L) / 100 percent
```

The cutoff is inclusive. Distinct keys with identical compact streams are
charged one edit, reserving 100% for exact groups. For example, one edit
in a pair whose longer stream contains 11 tokens scores 90.90% and qualifies
at a 90% cutoff. The score describes structural similarity. Whether two
functions behave the same depends on Python semantics and runtime context.
[Scoring and verification](../src/similarity.rs)

## How Biopsy avoids unnecessary comparisons

The search operates on one token stream per distinct exact key. For each
length-compatible pair, it uses the longer stream's edit budget `k`.

1. **Token count.** A size difference of more than `k` requires too many
   insertions or deletions. The length-sorted search uses this bound to limit
   the range of candidates.
2. **Disjoint four-token blocks.** Biopsy splits the longer stream into
   nonoverlapping blocks of four tokens and indexes them. One edit can spoil
   at most one block. If the longer stream has `B` blocks, at least `B − k`
   must occur somewhere in the shorter stream. This filter can overcount
   repeated blocks, so a surviving candidate still needs verification.
   The search checks small candidate ranges directly and includes candidates
   whose budget gives them no required block hits.
3. **Trigram counts.** The verifier compares histograms of overlapping
   three-token windows. One edit can remove up to three windows and add up to
   three, so a total absolute histogram difference greater than `6k`
   rules out the pair. Bucket collisions and capped counts can weaken this bound.
4. **Banded edit distance.** The verifier trims shared prefixes and suffixes,
   then computes the exact edit distance inside the band of positions that
   can stay within the budget. It reuses two rows and stops when the budget
   can no longer be met.

Each filter is a necessary condition for a qualifying token-level match.
The final distance determines the score. [Block index](../src/similarity/index.rs) ·
[Verifier](../src/similarity.rs) · [Partition-based similarity joins](https://doi.org/10.14778/2078331.2078340)

## Clustering and reporting

The scanner treats each distinct exact key as a vertex and each verified
above-cutoff match as a weighted edge. Only distinct keys need to be compared.
The report expands each key to all of its source locations, including exact
copies. An unmatched key still produces a 100% group if it has at least two
occurrences.

- Complete linkage merges the two clusters with the strongest minimum score
  between their members. A merge requires every cross-cluster pair to qualify.
  The merged cluster keeps only neighbors common to both clusters, using the
  smaller of the two scores for each neighbor. Ties use candidate order by
  normalized token count and first source location. The reported score is the
  minimum pair score across the group.
- Connected components joins clusters whenever a verified match connects them.
  The reported score is the minimum qualifying edge score in the component.
  Some member pairs may fall below the cutoff.

The CLI sorts groups by descending priority. Priority is the smallest
executable statement count among the definitions in the group multiplied by
the reported similarity as a fraction. Statements inside loops and branches
count. Standalone string literals and nested function or class definitions
are excluded from the enclosing function's count. Priority ties use
source-location order, as do the definitions within each group. Priority
affects display order and does not change group membership.

## Performance

Expected exact grouping work is proportional to the total encoded key size
under normal hash-map load. Nested candidates can encode the same subtree more
than once. At cutoffs of 75% or below, four-token blocks provide no minimum
hit count, so candidate selection falls back to length filtering. Clustering
reduces report size. The near search can still consider quadratically many
candidate pairs. Complete linkage maintains one merge priority per candidate
and uses a matrix of two-byte scores when the match graph is dense. A dense set
of matches can still require quadratic memory. Connected components consumes
bounded batches of matches and uses a disjoint-set structure with memory
linear in the number of distinct keys for grouping.
[Clustering](../src/similarity/cluster.rs) · [CLI reporting](../src/biopsy/_cli.py) · [Historical exact-match benchmarks](benchmarks/duplicate-python-functions.md)
