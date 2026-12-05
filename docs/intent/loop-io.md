# Intent for per-item I/O in Python loops

- **Outcome** — Show where a `for` or `async for` loop can issue a database
  operation or HTTP request for each item.
- **Evidence** — A loop target reaches a traced argument of a resolved I/O
  operation, directly or through one statically resolved helper. Follow simple
  assignments and positional or keyword arguments. Require a direct `await`
  for async calls. Identify the loop value, the call, and the supporting location.
- **Command** — `biopsy loop-io [path]` is advisory and exits 0 for findings
  or 2 for scan failures.
- **Coverage** — Keep API identity, execution mode, and traced arguments in a
  declarative registry. Maintain the [supported call table](../loop-io.md)
  alongside tests for matching and nearby nonmatching cases.
- **Boundaries** — Use static source evidence. Leave loop-invariant retries,
  lazy ORM attributes, dynamically resolved calls, scheduling and indirect
  awaiting, and multi-helper call chains outside the first version.
