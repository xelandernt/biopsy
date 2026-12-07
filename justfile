[default]
_:
    @just --list --list-submodules


install:
    uv sync --locked

hooks:
    uv run --locked prek install

check: lint-check test

lint: lint-fix check

[private]
lint-fix:
    uv run --locked ruff check --fix-only .
    # See MAINTENANCE.md for the SHA-256 workaround.
    uv run --locked cargo clippy --locked --fix --allow-dirty --allow-staged --all-targets {{ if `git rev-parse --show-object-format 2>/dev/null || true` == "sha256" { "--allow-no-vcs" } else { "" } }}
    uv run --locked ruff format .
    cargo fmt --all

[private]
lint-check:
    uv run --locked ruff check .
    uv run --locked ruff format --check .
    uv run --locked ty check
    cargo fmt --all --check
    uv run --locked cargo clippy --locked --all-targets -- -D warnings

test:
    uv run --locked pytest
    uv run --locked cargo test --locked

fmt:
    uv run --locked ruff format .
    cargo fmt --all

build:
    uv build

docs:
    UV_PROJECT_ENVIRONMENT=.venv-docs uv run --no-active --locked --only-group docs zensical serve
