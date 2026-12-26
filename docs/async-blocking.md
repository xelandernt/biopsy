# Blocking calls in async Python functions

`biopsy blocking [path]` reports `async` functions that call a synchronous
helper that blocks, for example by sending an HTTP request or running a
subprocess. Until the helper returns, no other task on the event loop can run.

A finding names the async function, the helpers it goes through, and the
blocking call. The first location is the helper call in the async function. The
second is the blocking call. Findings are advisory and exit 0. Scan errors
exit 2.

## Recognized calls

<!-- calls:start -->

| Module | Calls |
| --- | --- |
| `httpx` | `delete`, `get`, `head`, `options`, `patch`, `post`, `put`, `request` |
| `os` | `system` |
| `requests` | `delete`, `get`, `head`, `options`, `patch`, `post`, `put`, `request` |
| `subprocess` | `call`, `check_call`, `check_output`, `getoutput`, `getstatusoutput`, `run` |
| `time` | `sleep` |
| `urllib.request` | `urlopen` |

<!-- calls:end -->

[Ruff's `ASYNC` rules](https://docs.astral.sh/ruff/rules/#flake8-async-async)
report these calls when an async function makes them directly. Biopsy reports
only the ones behind a helper.

Biopsy follows a chain of up to three helpers, including helpers imported from
other files in the scan. Scan the whole package rather than one file so that
Biopsy can find them. It resolves imports and aliases statically, without
importing third-party packages or running project code.

Biopsy does not follow methods, decorated functions, or generators. It does not
report calls on client objects such as `httpx.Client`, file access, or slow
computations.

## Example

In `media.py`, `describe` calls `duration`, which waits for `ffprobe`.

```python
import subprocess


def duration(path: str) -> str:
    command = ["ffprobe", "-show_entries", "format=duration", path]
    return subprocess.run(command, capture_output=True, text=True).stdout


async def describe(path: str) -> str:
    return f"{path}: {duration(path)}"
```

```sh
uvx biopsy blocking media.py
```

``` { .text .no-copy }
media.py:10: async describe() can block the event loop: duration() calls subprocess.run() (see media.py:6)
```

Running the helper in a thread keeps the event loop free, and Biopsy no longer
reports it.

```python
async def describe(path: str) -> str:
    return f"{path}: {await asyncio.to_thread(duration, path)}"
```
