# Per-item I/O in Python loops

Run `biopsy loop-io [path]` to find HTTP requests and SQL executions that can
run once per item. A finding identifies a loop variable and the I/O call that
uses it. For a direct call, the secondary location is the loop header. When
Biopsy follows a helper, it reports the helper call in the loop and the I/O
operation inside the helper. Findings are advisory and exit 0. Scan errors
exit 2.

## Supported APIs

Biopsy resolves imports and aliases statically using the files in the scan.
It recognizes receivers from parameter annotations, direct constructor calls,
and simple local assignments or context managers using those constructors.
Scanning does not import third-party packages or execute project code.
Biopsy follows one undecorated function call, including an imported helper
when its file is part of the scan. Both async helpers and async I/O calls need
a direct `await` at their respective call sites. The scan covers `for` and
`async for` statement bodies. Comprehensions, lazy or dynamically resolved
calls, and deeper call chains are outside its scope.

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

Scan a directory to follow a helper imported from another file.

```python
from queries import load_user

for user_id in user_ids:
    load_user(session, user_id=user_id)  # reported if it executes a query using user_id
```

See the public signatures in the [Requests API](https://docs.python-requests.org/en/latest/api/),
[HTTPX API](https://www.python-httpx.org/api/), and [SQLAlchemy session API](https://docs.sqlalchemy.org/en/20/orm/session_api.html).
