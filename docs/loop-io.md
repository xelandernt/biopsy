# Per-item I/O in Python loops

Run `biopsy loop-io [path]` to find HTTP requests and SQL executions that can
run once per item. A finding identifies a loop variable and the I/O call that
uses it. Findings are advisory and exit 0. Scan errors exit 2.

## Supported APIs

Biopsy resolves imports and aliases statically using the files in the scan.
It recognizes receivers from parameter annotations, direct constructor calls,
and simple local assignments or context managers using those constructors.
Scanning does not import third-party packages or execute project code.

The numbers in parentheses are one-based positional argument slots, excluding
`self`. All listed arguments can also be supplied by keyword. An argument name
without a number is matched only by keyword. Awaited entries require a direct
`await` of the call.

<!-- registry:start -->

| Module or receiver type | Calls | Traced arguments | Execution |
| --- | --- | --- | --- |
| `requests`, `requests.api` | `request` | `url` (2), `params`, `data`, `json`, `files` | Immediate |
| `requests`, `requests.api` | `get` | `url` (1), `params` (2), `data`, `json`, `files` | Immediate |
| `requests`, `requests.api` | `options`, `head`, `delete` | `url` (1), `params`, `data`, `json`, `files` | Immediate |
| `requests`, `requests.api` | `post` | `url` (1), `data` (2), `json` (3), `params`, `files` | Immediate |
| `requests`, `requests.api` | `put`, `patch` | `url` (1), `data` (2), `params`, `json`, `files` | Immediate |
| `requests.Session`, `requests.sessions.Session` | `request` | `url` (2), `params` (3), `data` (4), `json` (16), `files` (7) | Immediate |
| `requests.Session`, `requests.sessions.Session` | `get`, `options`, `head`, `delete` | `url` (1), `params`, `data`, `json`, `files` | Immediate |
| `requests.Session`, `requests.sessions.Session` | `post` | `url` (1), `data` (2), `json` (3), `params`, `files` | Immediate |
| `requests.Session`, `requests.sessions.Session` | `put`, `patch` | `url` (1), `data` (2), `params`, `json`, `files` | Immediate |
| `httpx` | `request` | `url` (2), `params`, `content`, `data`, `files`, `json` | Immediate |
| `httpx` | `get`, `options`, `head`, `delete` | `url` (1), `params` | Immediate |
| `httpx` | `post`, `put`, `patch` | `url` (1), `params`, `content`, `data`, `files`, `json` | Immediate |
| `httpx.Client` | `request` | `url` (2), `params`, `content`, `data`, `files`, `json` | Immediate |
| `httpx.Client` | `get`, `options`, `head`, `delete` | `url` (1), `params` | Immediate |
| `httpx.Client` | `post`, `put`, `patch` | `url` (1), `params`, `content`, `data`, `files`, `json` | Immediate |
| `httpx.AsyncClient` | `request` | `url` (2), `params`, `content`, `data`, `files`, `json` | Awaited |
| `httpx.AsyncClient` | `get`, `options`, `head`, `delete` | `url` (1), `params` | Awaited |
| `httpx.AsyncClient` | `post`, `put`, `patch` | `url` (1), `params`, `content`, `data`, `files`, `json` | Awaited |
| `sqlalchemy.orm.Session`, `sqlalchemy.orm.session.Session` | `execute`, `scalar`, `scalars` | `statement` (1), `params` (2) | Immediate |
| `sqlalchemy.ext.asyncio.AsyncSession`, `sqlalchemy.ext.asyncio.session.AsyncSession` | `execute`, `scalar`, `scalars` | `statement` (1), `params` (2) | Awaited |

<!-- registry:end -->

The registry lives in [`src/loop_io/apis.rs`](../src/loop_io/apis.rs). To add a
signature, record its resolved identity, traced arguments, and execution mode.
Update this table and add a triggering example and a nearby example that should
produce no finding. A Rust test compares the table with the registry.

## Examples

```python
import requests

for item_id in ids:
    url = f"https://example.test/items/{item_id}"
    requests.get(url, timeout=5)  # reported
```

A retry loop that always makes the same request has no loop value in its URL
or payload. A loop that stages objects with SQLAlchemy `Session.add()` and
executes once afterward also produces no finding.
