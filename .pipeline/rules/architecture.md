# Architecture

Read by `/architecture`, `/architecture-critique`, `/write-code`, `/review`. Slot: `architecture`.

## The boundary rules are not in this file

Read each crate's dependencies in `Cargo.toml` and how they talk in `docs/architecture/overview.md`.
Never infer a boundary from an existing import or copy the rules into a plan. Production code never
uses test code (see `CLAUDE.md`).

Name new dependencies in the plan. Changing a principle or making an exception needs a founder
ruling. Clear violations in the same pull request that introduces a rule.

## Scans, not lists

Never hardcode a package path in a script, guard or config — discover by scanning the role roots
(`applications/`, `crates/`, `framework/`, `tools/`), and **hard-fail when a scan finds nothing.** A
guard wired to zero files prints nothing and reads as passing forever. When you move files, check
what was pointing at them.

## Migrations are full

Move every caller and all data to the new shape in the same change, then delete the old one. No compat
layer, alias, shim, dual-write or dead code left behind. If a bridge is genuinely unavoidable, say so
to the maintainer instead of quietly leaving one.

## Before you trace by hand

For "where is this used" and "what does changing this touch", search by name with `rg -a`, in code,
scripts, workflows and docs. A "no matches" is not proof of unused; confirm with a build.
