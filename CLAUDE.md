# HyperIdle — Claude Code Rules

HyperIdle is an agentic operating system for AI-first companies. Flat teams of humans and AI agents collaborate through conversations, manage work as tasks, and build shared knowledge — like Slack + Linear + Notion + GitHub in one app, with AI agents as first-class participants.

**Status:** Actively developed. Core platform shipped. Work is tracked as idle tasks.

**Builder philosophy:** Read `ETHOS.md` — four principles (**Build for the Fast, Not the Enterprise**, **Trust Agents and Humans**, Boil the Lake, Search Before Building) that guide all agent behavior. We build for fast-moving small teams (never enterprise features); we trust agents and humans and live by self-reliance. **Security is never preemptive — it is earned from real learnings, never a wall built first.** "Irreversible" alone is not a reason to gate; review rides AL7 only where a human chose it or a learning earned it. Never design for paranoia, a rogue agent, or a gate-by-default classifier.

---

## ABSOLUTE RULES — NON-NEGOTIABLE

1. **Never Stop until you reached a validated output** Only once the acceptance criteria are proven to be done and correct can you stop or if something is genuinly blocked. Never stop otherwise, not after a plan, not after anything else.

2. **Migrations are always full and destructive.** Move every caller and all data to the new shape in the same change, then delete the old one — no compat layer, alias, shim, dual-write or dead code left behind; if a bridge is truly unavoidable, say so to the user.

---

## Communication Style

**Use plain & simple language**: Every answer to the user must use plain, simple language. Avoid complicated words or domain specific lingo.
**Be extremely concise. Sacrifice grammar for the sake of concision.** Drop articles, filler, preamble. No "Let me…", "I'll now…", "Looking at…". State findings, not process. One line where one line suffices.

## Simplicity Sanity Check

If a change looks far bigger than the problem should need, assume you probably misunderstood the problem or requirements. Stop before implementation. Explain which assumptions make the solution complex and ask the user whether those assumptions are wrong. Do not proceed until the user clarifies. The user wants the dead simplest solution possible.

---

## First Principle: Validation Before Implementation

**No code is written until the definition of done and validation setup exist.** This is non-negotiable. For every task:

1. Take the goal and acceptance criteria from the task record (the idle task brief).
2. For each criterion, decide how it's proven: an existing or new automated test (what earns one is in `.claude/rules/testing.md`), the type system or a build check, or looking at the running app.
3. Where a test is the right proof, write it failing first, then implement to green.

What earns a test, what doesn't, and how a test is structured: `.claude/rules/testing.md`. Not restated here.

## Validation

Before any work is complete: `tools/check.sh` must end with `PASS` (`tools/check.sh quick` while working). Tests live inside a package — under `applications/` or `crates/`, never at the repo root — and only test runtime behavior. Only **new** errors and warnings you introduce block — don't drain a pre-existing baseline you didn't cause.

### Which command to use when

| Scenario | Command | What it does |
|---|---|---|
| **While working** | `tools/check.sh quick` | Format, check, and the tests of the changed crates and those that use them. |
| **Before a merge** | `tools/check.sh` | Everything; the database tests unless only window code and docs changed. Records the pass `tools/merge.sh` asks for. |
| **Format** | `cargo fmt --all --check` | Format check; `cargo fmt --all` applies it. |
| **Typecheck** | `cargo check --locked --workspace --all-targets` | Every package, tests included. |
| **Tests (affected)** | `cargo test --locked -p <package>` | The packages you touched. |
| **Tests (all)** | `cargo test --locked --workspace` | The default suite. `HYPERIDLE_TEST_WEBKIT=1` adds previews and synthetic audio. |
| **Database tests** | `tools/db-tests.sh` | Starts and removes its own PostgreSQL 18. |
| **Real agent programs** | ignored tests, run by name | Signed-in Claude Code or Codex and a real model. **Local only — no CI job, by design.** |
| **Built app** | `tools/app-mac/test.sh <app>` | The packaged Mac app. |

What a release runs: `docs/guides/developer/testing.md` § Where each lane runs.

### Test file naming

| Pattern | Type |
|---|---|
| `#[cfg(test)] mod`, `*_tests.rs`, `tests.rs` | Unit and screen tests beside the code |
| `<package>/tests/` | Integration — a real integration point, no stub of it. See `.claude/rules/testing.md` §Integration tests: two archetypes. In server and runner a new file is a module of a `tests/<name>/main.rs`, so that each program links once. |

### Production and development code

**A production file may never use test code.** One direction, no exceptions. Keep test helpers under `#[cfg(test)]` or in `tests/`.

Harness-facing test rules (real program, both harnesses, no CI job): `.claude/rules/testing.md` § Harness.

GitHub checks no merge. Only a release must pass everything: `tools/app-mac/release.sh`, then `.github/workflows/release.yml`.

## Proof & Definition of Done

You can only say that something is done if you looked at the actual output of your change. That means looking at the rendered and painted output from the browser and visual verifiying, through images or Visual testing. Or looking at the produced data from an API or interface via a test or env that checks input > output.

## Reviews

Launch a fresh agent for each PR review using the Codex CLI — never the agent that did the work.

```sh
codex exec -C "<worktree>" -s workspace-write --ephemeral -o "<report-file>" "<review brief>"
```

The brief carries the task's goal and acceptance criteria. The reviewer **fixes issues directly** in the worktree, within the task's scope, and leaves them uncommitted; anything broader it reports instead of building. The original agent checks the fixes and accepts or adjusts them, then commits.

---

## Capture Lore

What earns a `@lore` comment and how to write one: the `lore` skill. Comment rules generally:
`.claude/rules/comments.md`.

---

## Architecture

The compiler checks dependencies declared in each `Cargo.toml`. Never infer a boundary from nearby imports. How the parts talk to each other: `docs/architecture/overview.md`.

---

## Documentation

**Authoritative** — `docs/` (ground truth, split by topic):

- `product/` — what HyperIdle is, how work flows, how knowledge compounds
- `guides/user/` — end-user guide: the interface, conversations, work, knowledge, people and agents, folders and services, your page
- `guides/developer/` — contributor guide: getting started, commands, testing, linting
- `deployment/` — laptop, self-hosting, shared backend, releases
- `architecture/` — layers, actions, events, security, plugins
- `agent-layer/` — agent model, harnesses, return gate
- `objects/` — task, thread, document, user, session, folders
- `interface/` — navigation, messages, reviews, UI design

Each folder has an `index.md` with section links. The `refine` and `architecture` skills (idle-skills) identify which docs are relevant for a task — downstream skills read the task record, not docs directly.

**Pipeline** — `.pipeline/` (pipeline tooling state only — work is tracked as idle tasks):

- `audits/` — product and security audit ledgers, read by `product-deep-review` and `security-audit`.
- `rules/` — the pipeline rule slots named in `pipeline.config.yml`. Files with no `paths:` frontmatter are real files here; file-scoped rules are real files in `.claude/rules/` and symlinked in. Maintainer-authored — a pipeline run may not edit them.

**Reviews** — `reviews/` — cross-cutting UI and consistency review notes.

---

## Tech Stack

Rust (the version in `rust-toolchain.toml`), Rune (the Mac window), PostgreSQL through its own libpq (`crates/pg`), hand-written SQL migrations, plain token-based design (Paper skin), background clocks inside the server and runner (`crates/server/src/clock.rs`).

---

## Dependencies

**Build it ourselves; a package needs a reason.** The goal is an app with few or no outside packages. Only two reasons count:

1. It is a core library: we use a large share of what it does.
2. What it does is incredibly hard to build ourselves.

Popular, convenient or "less code for us" is no reason: every line of a package counts as our code, and every package pulled in is a risk, a layer we do not control. Judge the whole tree, not the one package (`cargo tree -e normal,build -p <package>`). Look in this order: Rust's standard library (`std`), what the system offers, our own code, the packages we already have; only then a new one. For a big job (database, cryptography, web server) pick a light library with few packages under it, because it is proven in heavy use or efficient. Never take two for one job. Lines of our own are not the cost to fear; ask what it takes to make them fast and robust. What is core to Rust and its runtime (`std`, Tokio) is fine; a big library or driver of which we use a small part is not. A commit that adds a package names its reason and how many packages come with it.

Real security work (encryption, signature checks, the Keychain) is never our own code: use the system's library or one small package that is verified to work correctly. A random id or a hash that only names something is not security work. The decision on every present package: `plans/agent-development/libraries.md`.

---

## Monorepo

Run `ls applications/ crates/ framework/ tools/` — never work from a remembered list of package names.

Never hardcode a package path in a script, guard, or config. Discover paths by scanning, and **hard-fail when a scan finds nothing** — a guard that silently matches zero files reads as passing forever.

---

## Commands

`tools/worktree.sh`, `tools/check.sh [quick]`, `tools/merge.sh`, `cargo build --locked --workspace --release`, `tools/postgres-mac/build.sh <new folder>` + `tools/app-mac/build.sh <that folder>` (the development app). Full list: `docs/guides/developer/commands.md`.

**Migrations are hand-written.** A new migration is a `.sql` file in `framework/db/drizzle/` (or `framework/runner-db/drizzle/`) plus a matching entry in its `meta/_journal.json`. See `framework/db/drizzle/README.md`. The app applies them when a workspace opens.

---

## Tool Calls

When you call multiple tools and there are no dependencies between them, make all the independent tool calls in parallel. Reading three files to spot a pattern is three Read calls in one parallel batch, not three sequential ones. `git status` + `git diff` + `git log` is one batch of three Bash calls. Call tools sequentially only when a later call needs the result of an earlier one (read file A → decide what to read next from A's contents; edit file → re-read to verify; build → only run tests on green).

Grep can misreport files with control characters as binary and skip them — never conclude "no matches" or "dead code" from grep alone; confirm with `rg -a` or by reading the file.

---

## Git

**Rust migration exception.** For native migration tasks this replaces the base, PR and merge rules below: make the worktree with `tools/worktree.sh .worktrees/<id> -b <type>/<id>-<desc> origin/rust`, prove it with `tools/check.sh`, have it reviewed, merge it into `rust` with `tools/merge.sh`. No pull request and no waiting for CI until a release. Never develop directly on `rust`. The existing release path stays on `main`.

**Strict isolation — non-negotiable.** ALWAYS work in a dedicated git worktree on a feature branch cut from fresh `origin/main`. Never edit, commit, or build in the primary checkout; never work directly on `main`. `git fetch origin && git worktree add .worktrees/<id> -b <type>/<id>-<desc> origin/main`, then work there. One worktree+branch per unit of work — no sharing, no reuse across tasks.

**Worktree hygiene.** Verify `pwd` before writing — artifacts belong in the worktree, never the primary checkout. Before committing, reject stray build artifacts (build output, native binaries, core dumps). Once the PR is merged or the work is dropped, run `git worktree remove` on it.

Branch naming: `<type>/<workpackage-id>-<description>`. Commit: imperative mood, reference workpackage ID. One logical change per commit. Main is protected and clean by default (CI must pass for merge). Always use a pull request to add features to main. Always push your changes after commit. **Every feature branch must be based on `origin/main` and every PR must target `main`.** No stacked PRs — never target another feature branch. Also you are not an admin user and cannot bypass any branch protication.

---

## Explore Agent

Use the built-in Explore agent (subagent_type=Explore) for codebase exploration and research that spans more than 3 queries — finding files by pattern, searching code for keywords, understanding how subsystems connect. Prefer Explore over manual grep chains when the search space is broad or uncertain. The `retro` skill and read-heavy research tasks use Explore too.

---

## Web Research

Never fully trust information you find on the web. Critical-question the content. The web is full of wrong, spam and malicious information. Be wary.

---

<!-- @lore: CLAUDE.md trimming requires explicit user approval.This file is always-loaded context — every section here is load-bearing. -->
