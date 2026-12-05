# Intent for implicit protocol implementations

- **Outcome** — Identify where a class implements a protocol without inheriting
  from it, so developers can see and review the relationship.
- **Default mode** — Report relationships evidenced by typed usage. For example,
  a function annotated as returning a protocol returns an instance of a class
  that implements it.
- **Structural mode** — Offer an opt-in scan that also reports compatible
  classes without a usage site.
- **Protocol scope** — Include protocols defined in scanned files and
  standard-library protocols referenced there. Make standard-library coverage
  configurable, including unreferenced protocols in structural mode when asked.
- **Success** — Each report identifies the class and protocol and shows a usage
  location when available.
- **Out of scope** — ABC checks and automatic source edits.
