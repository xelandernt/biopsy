# Duplicate Python functions: release-wheel baseline

These measurements predate near matching. On current builds,
`biopsy duplicates` selects the exact-only workload described here. See the
[matching algorithms](../function-matching.md) for the current search pipeline.

## Build and installed-wheel verification

- Biopsy: hardened, uncommitted integration worktree based on `0dd22c61db3a6a960c8cbc263e729a28b618f96068cfac17452c11274ede1583`, not that commit alone. Both wheels were rebuilt with the native nesting budget and bare-CR source decoding in place. They report `0.1.dev2+g0dd22c61d.d20261202`, the same version as the earlier pre-guard wheels; those wheels were not used.
- Host: Apple M4 (`Mac16,10`), 16 GiB RAM, macOS 26.5.2 (`25F84`), arm64. Toolchain: Rust/Cargo 1.95.0, Apple clang 17.0.0, uv 0.13.4. The wheels are tagged `cp311-cp311-macosx_11_0_arm64` and `cp314-cp314-macosx_11_0_arm64`; both builds reported Cargo's optimized `release` profile. The macOS tag is not a test of older macOS releases.

From the worktree root (`$tmp` is a fresh temporary directory and `$cargo_target` is an absolute path; this run reused the earlier Cargo target directory):

```sh
export CARGO_TARGET_DIR="$cargo_target"
# Build the 3.14 wheel from the newly generated sdist.
uv build --python 3.14.5 --out-dir "$tmp/dist314"
uv build --python 3.11.14 --wheel --out-dir "$tmp/dist311"

for spec in 311:3.11.14 314:3.14.5; do
    abi=${spec%:*}
    version=${spec#*:}
    uv venv --python "$version" "$tmp/venv$abi"
    uv pip install --no-deps --python "$tmp/venv$abi/bin/python" "$tmp/dist$abi/"*.whl
    uv pip check --python "$tmp/venv$abi/bin/python"
done
```

Both wheel installs passed `uv pip check`. From outside the checkout, `python -I` imported `biopsy._native` from each temporary environment and wheel metadata exposed `biopsy = biopsy._cli:main`. The Python suite was copied outside the checkout and run with `python -I -m pytest --import-mode=importlib` against each wheel in separate test environments: 25 passed and 1 skipped per interpreter (the filesystem did not permit the surrogate filename used by the skipped test). The suite covered over-budget source, bare-CR and mixed-newline encoding declarations, and BOM handling.

The installed command passed top-level and `check` help, an empty directory and a differing-literal pair (exit `0`), and a recursive cross-file duplicate with renamed parameters and a CP1252 coding declaration (exit `1`, exact locations and repeatable stdout). Changing that CP1252 file from LF to bare CR preserved the report and line numbers. Adding a malformed file preserved the duplicate report, produced a diagnostic on stderr and returned `2`. Replacing it with valid Python 3.14 template-string source restored exit `1` with no diagnostics, including on CPython 3.11. Invalid CLI arguments returned `2`.

## Corpora and checks

The real corpus is the whole tracked tree of [Requests v2.32.5](https://github.com/psf/requests/tree/b25c87d7cb8d6a18a37fa12442b5f883f9e41741) (commit `b25c87d7cb8d6a18a37fa12442b5f883f9e41741`), re-extracted with `git archive` from the existing shallow clone of that tag. It includes tests and examples; no dependencies were installed and no file filters were applied beyond Biopsy's defaults. File counts and byte totals below cover `.py` inputs only; definition counts come from a separate CPython 3.14 AST walk (`FunctionDef` and `AsyncFunctionDef`).

The existing flat generated corpora were reused after checking their contents against the recipe below. They use 100 definitions per file. For zero-based definition index `i`, write to `part_{i//100:04d}.py`: `def f_{i:06d}(arg):`, then an indented `local = arg + L`, an indented `return local`, and a blank line. Use `x`/`arg` on even/odd indices and `value`/`result` on even/odd files. Use `L = 0` for shared bodies and `L = i + 1` otherwise. Shared indices are multiples of 50 in the mostly unique case (2% shared), and all other indices in the mostly duplicate case (98% shared). Each has one known short cross-file duplicate group.

The timed deep corpus uses three files (`a.py`, `b.py`, `c.py`) with one 50-definition chain per file, counting the root. Each begins with `def a_root():` (or `b_root`/`c_root`), then nested definitions `level_01` through `level_49` at four spaces per level. Each parent returns its immediate child function after that child's definition; the leaf returns `1` in the matching pair and `2` in the negative-control chain. The 50-level fixture stayed within the budget on both wheels. In a separate untimed check, the earlier 80-level fixture returned `2` on both wheels, with no stdout and a nesting-budget diagnostic at line 1 of each file.

| Corpus | `.py` files | Source bytes | Definitions | Duplicate groups | Reported locations |
| --- | ---: | ---: | ---: | ---: | ---: |
| Requests v2.32.5 | 36 | 377,442 | 669 | 14 | 35 |
| Mostly unique, 1k | 10 | 57,856 | 1,000 | 1 | 20 |
| Mostly duplicate, 1k | 10 | 56,037 | 1,000 | 1 | 980 |
| Mostly unique, 10k | 100 | 588,317 | 10,000 | 1 | 200 |
| Mostly duplicate, 10k | 100 | 560,577 | 10,000 | 1 | 9,800 |
| Mostly unique, 100k | 1,000 | 5,981,118 | 100,000 | 1 | 2,000 |
| Mostly duplicate, 100k | 1,000 | 5,607,777 | 100,000 | 1 | 98,000 |
| Deep, 50 levels | 3 | 34,773 | 150 | 50 | 100 |

Every benchmark run (including warm-ups) completed with exit `1` and empty stderr. Even the mostly unique cases intentionally contain a duplicate group. Generated reports matched a fixture-derived list of groups, names, locations, and ordering byte for byte. Requests output matched the preflight report byte for byte (SHA-256 `611597c1d0027562b4c28b600edc3fa002e640be67f53da84874ff239cc0a06e`); for example, it pairs `src/requests/models.py:705` (`Response.__enter__`) with `src/requests/sessions.py:451` (`Session.__enter__`). The real-repo report is a stability check, not an exhaustive correctness oracle.

## Measurements

Each run executed `$tmp/venv<abi>/bin/biopsy check` with the corpus as its working directory and stdout/stderr redirected to temporary regular files. One warm-up and five measured runs per wheel/corpus, sequentially, with no filesystem cache flush. Wall time is from `time.perf_counter_ns()` before process launch to process reaping; peak RSS is the child process's Darwin `wait4().ru_maxrss` (bytes converted to MiB). Corpus generation, AST inventory, and output checks are outside the timed interval. Wall time includes interpreter startup, file traversal and reading, native analysis, and report sorting and writing, but not rendering to a terminal.

| Corpus | 3.11.14 wall ms, median (min–max) | 3.11.14 peak RSS, max MiB | 3.14.5 wall ms, median (min–max) | 3.14.5 peak RSS, max MiB |
| --- | ---: | ---: | ---: | ---: |
| Requests v2.32.5 | 27.1 (27.0–27.6) | 23.8 | 34.8 (33.6–65.4) | 28.5 |
| Mostly unique, 1k | 20.2 (20.1–21.3) | 19.9 | 34.6 (30.8–47.1) | 24.7 |
| Mostly duplicate, 1k | 20.8 (20.6–21.1) | 19.9 | 33.6 (31.0–38.1) | 24.6 |
| Mostly unique, 10k | 39.7 (39.4–40.3) | 23.8 | 58.9 (53.5–73.1) | 28.9 |
| Mostly duplicate, 10k | 46.3 (45.2–47.0) | 24.0 | 56.4 (54.7–57.3) | 29.0 |
| Mostly unique, 100k | 236.3 (234.1–237.0) | 61.9 | 266.0 (250.1–308.8) | 67.3 |
| Mostly duplicate, 100k | 287.9 (285.4–294.0) | 66.8 | 388.0 (361.2–432.1) | 74.5 |
| Deep, 50 levels | 19.8 (19.3–21.6) | 19.8 | 32.8 (32.2–34.1) | 24.3 |

No phase instrumentation was added or used; parse, bind, encode, and group were not timed separately. The mostly duplicate 100k case writes 2,816,019 bytes of stdout versus 56,019 bytes for the mostly unique case, so the end-to-end difference cannot be attributed to grouping alone. These are warm-cache observations on one machine, with small homogeneous functions in the flat fixtures and one depth point in the nested fixture. They do not establish worst-case scaling, cross-platform performance, or a release threshold.
