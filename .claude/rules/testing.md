---
paths:
  - "**/*.rs"
---

# Testing Rules

## What a test is for

A test guarantees functionality: a rule our code decides, or in UI that something that must be shown
is shown, or that what the user does works. It must be able to fail when production breaks. If you
can't say what production change would turn it red, don't write it.

## Never a test

- **Types and shapes.** That's the compiler's job.
- **Freezing what a document says.** That's the document's job.
- **"X stays removed."** Deletion plus `cargo check` already prove that.
- **Reading source, the filesystem, or config** to check the repo itself. That's a build check, not a
  test.
- **A re-export**, or a copy of the implementation pasted inside the test.
- **DB-engine or library behavior** — you're testing Postgres or a crate, not your code.
- **An assert that can't fail** — existence-only (`is_some`, `is_ok` alone), an assert buried inside
  `if let`, or no assert at all.

If you can't express it as call the code → `assert_eq!(...)`, it's not a test.

## Coverage, not mirroring

An acceptance criterion is covered by a test — new or already existing; search before writing one. ACs
point at what to test. They are not a checklist to mirror one test per line, and "test all paths" is
not the standard — cover the branches that matter, not every combination.

## One home per rule

Test a rule once, at the lowest tier that owns it (the module that decides it, the component that
renders it). A higher tier proves wiring only: one success and one refusal per door, not the rule
again.

## Structure

- Tests live inside a package (`applications/`, `crates/`), never at the repo root.
- File naming — see `CLAUDE.md` § Test file naming. Not repeated here.
- Tests must not depend on execution order.
- Variants are table-driven — one row per distinct branch, not one test each.
- Deleting code deletes its tests and its test-only support code in the same change.
- A repeated setup gets one shared helper per package. Integration tests drive the real server —
  never a hand-built stand-in for a real port. A module-tier test may inject small fakes for the
  ports the module doesn't own, over a real DB — what's banned is re-implementing the port or the
  composition actually being proven.
- Test names say the behavior. No planning labels (track letters, work-item ids) — `taste.md` already
  rules that out everywhere. Keep file headers to ~5 lines. Comments in test files follow
  `.claude/rules/comments.md`, same as production code.

## TDD

Still the way we work: write the failing test for the behavior first, then the code that turns it
green. The red phase is scaffolding — once green, drop what only existed to force the failure.

## UI

- Screen tests drive Rune's test runtime and assert what the user sees or does — not internal
  structure, pixel values, or styling.
- What only a real window proves — layout, scroll, focus, real pointer events — is looked at in the
  built app. Keep screenshots out of tests. A failing test gets fixed or deleted, never hidden.

## Harness (agentic)

One test per behavior, looping over Claude Code and Codex with their own expected values. Drive the production
config — never a subset, never a stub. A missing program fails the run, it never skips to green.

These tests are `#[ignore]`d with a note saying what they need — two real programs and real model
credentials — so they run locally only, by name. If you change how the runner drives a program
(`crates/runner/`) or touch a harness-facing test, run it yourself and get it green before shipping —
nothing downstream will catch it for you.

Mechanism: `docs/guides/developer/testing.md`.

## Migrations

A migration test lives only as long as a deployed database can still sit before that migration. Once
nothing does, delete it. Keep one empty-database-to-latest run as the standing check.

## Integration tests: two archetypes

Decide by one question: **is the harness / agent / CLI itself the thing under test?**

- **No → service integration.** Real PostgreSQL + the real server (`crates/server/tests/support`).
- **Yes → harness integration.** The real installed program, real LLM, both harnesses, zero stubs —
  see Harness above.

If any part of the path is stubbed or scripted, it isn't an integration test — it's a mislabeled
unit test. Test the pure logic as a unit test instead, or run it against the real thing.

## Other rules

- Share setup through package fixtures. Clean up background work and isolate harness runs.
- Database tests use a disposable PostgreSQL only — never a production cluster.
- Use the smallest model each login allows. Never raise it to get green — a test that only works on
  a bigger model means the feature is wrong, not the model.
- Poll for a condition, never wait a fixed time. Keep real filesystem watcher tests opt-in.
