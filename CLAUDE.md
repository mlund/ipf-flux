# Agent instructions for faunus-rs

Applies to all coding agents (Claude Code, Codex, ...)

Upon startup, load these two skills:

- Deep modules: https://deepwiki.com/mattpocock/skills/4.1.4-designing-deep-modules
- TDD: https://raw.githubusercontent.com/mattpocock/skills/refs/heads/main/skills/engineering/tdd/SKILL.md

## Design

- Prefer deep modules with a minimal public API (load this [skill](https://deepwiki.com/mattpocock/skills/4.1.4-designing-deep-modules)).
- Make misuse hard: newtypes, enums, type-state over documented conventions.
- Internal state is the module's job, not the caller's; hide it behind the interface.
- Avoid panics under normal use; return errors.
- I/O must work on macOS, Linux and Windows.

## Rust

- Idiomatic Rust, descriptive names.
- Use the LSP tool / rust-analyzer where possible.
- Comments explain *why*, not *what*; unicode for math.

## Testing

- Test-driven development (load this [skill](https://raw.githubusercontent.com/mattpocock/skills/refs/heads/main/skills/engineering/tdd/SKILL.md)).
- Unit tests should test real, non-trivial edge cases. Trust that Rust `rng` and other stable APIs are working -> don't overtest
- Don't litter with weak tests. Before adding one, ask "which line of *our* code fails if this regresses?" — if the answer is a std/serde/rng line, or nothing, don't write it. Concretely, avoid:
  - Per the TDD skill above: "expected values must come from literals, examples, or the spec, not from re-implementing the logic in the test" — a physics formula copied into the test only checks agreement with itself.
  - A builder test that only checks a getter echoes what a setter set, when an equivalent YAML-deserialize test already covers the same field.
  - A second test that reruns the same branch with different numbers and asserts nothing new.
  - Keep internal test documentation brief, to the point, and focus on why.


## Workflow

- Finish complex tasks / plans with `/code-review`, then `/simplify`.
- Spend review *agents* (subagents, multi-agent workflows) only where the task is
  complex enough to repay them. A small or mechanical diff — say, one attribute
  repeated across ten types — is reviewed inline, or not at all.
- Keep commit, PR and issue messages brief. Never append co-authorship lines.

## Before committing

- `cargo fmt`
- `cargo clippy --tests --no-deps`
