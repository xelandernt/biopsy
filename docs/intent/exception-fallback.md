# Intent for matching exception and normal returns

- **Outcome** — Show where an exception and ordinary execution return the same
  empty value to a Python caller.
- **Evidence** — An `except` handler and a normal path through its `try`
  statement explicitly return the same one of `None`, `[]`, `{}`, `()`, or
  `""`. Recognize a return in the `try` or `else`, or in the first statement
  reached after the `try`. Track straight-line code and `if` branches. Support
  all ordinary exception types, tuples, and bare `except`.
- **Command** — `biopsy exception-fallback [path]` reports both locations.
  Findings are advisory and exit 0. Scan failures exit 2.
- **Boundaries** — Match literals by kind and value. Skip possible control
  transfers from `finally` and leave inferred return values and arbitrary
  control flow for future work. A handler can log the exception and still
  return the same value as the normal path.
