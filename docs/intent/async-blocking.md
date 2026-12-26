# Intent for blocking calls in async Python functions

- **Outcome** — Show where an async function can stall the event loop because a
  helper it calls waits for a network reply, a process, or a timer.
- **Evidence** — A call in an `async def` resolves to an undecorated synchronous
  function that makes a recognized blocking call, directly or through further
  helpers. Follow at most three helpers. Identify the chain, the call in the
  async function, and the blocking call.
- **Command** — `biopsy blocking [path]` is advisory and exits 0 for findings
  or 2 for scan failures.
- **Coverage** — List only calls that Ruff's `ASYNC` rules report when an async
  function makes them directly. Maintain the
  [table of recognized calls](../async-blocking.md) with the code.
- **Boundaries** — Leave direct calls to Ruff. Leave methods, decorated
  functions, generators, client objects, file access, and slow computations
  outside the first version.
