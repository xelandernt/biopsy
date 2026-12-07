# AGENTS.md

## Guidelines

!Very important!
Whenever doing any work and there is a decision to be made, ASK THE USER! In particular when you are deciding
on user experience, public apis, or default functionality.

## Rust

Always load and apply the `$rust-best-practices` skill when writing or editing Rust code.

## Typing

To the best of the ability:

- typing.Any should be avoided
- typing.cast() should be avoided
- $ type:ignore or similar comments should be avoided

## Backwards Compatibility

!Important! No Backwards Compatibility needs to be supported unless explicitly requested.


## Architecture

Store architecture and decisions in `ARCHITECTURE.md`.

## Release maintenance

Repository maintenance information is stored in [MAINTENANCE.md](MAINTENANCE.md).
