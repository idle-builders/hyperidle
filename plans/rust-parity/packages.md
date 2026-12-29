# How to work on a package

For whoever builds or reviews one small package of the [rebuild](plan.md). The task says what the package must reach. This page says how.

## The one rule

The native app becomes the same application as the old one: same look, same words, same behaviour, same answers. The old code decides every question. Read it to the exact value, word, order, limit and state before writing. Nothing is improved, added or left out. Build it the way Rust and Rune do it best, not as a translation of the TypeScript.

If the old app does something that looks wrong, copy the result and say so in your report. If a rule in the task cannot be met, stop and say why.

## Where things are

| | |
|---|---|
| Old app | the checkout of `main` at `33b22b39c` named in your task. Read and run it, never change its files |
| Comparison reports | `plans/rust-parity/a-` to `l-`. They were made by reading code: check a row against the old code before you rely on it |
| Rune | the pinned revision in `applications/native/Cargo.toml`, source under `~/.cargo/git/checkouts/rune-*`. Look a method up in its `docs/api-index.md` before you use it |
| Demo company | `crates/parity`: `tools/parity/demo.sh` opens the native app on it, tests load it with `hyperidle_parity::load` |
| Old server's answers | `crates/parity/recorded`, made by `tools/parity/record.sh <old app>`. With `HYPERIDLE_TEST_PG` set, `cargo test -p hyperidle-parity --test compare -- --ignored the_rust` asks the Rust server the same. `open.txt` lists every known difference; whoever fixes one runs it with `HYPERIDLE_PARITY_ACCEPT=1` and checks that the list only got shorter |
| Native app | `applications/native/src`. Server `crates/server`, runner `crates/runner`, database `crates/storage` |

`AGENTS.md` and `.claude/rules` describe the old TypeScript app. On this branch the Rust commands in `docs/guides/developer/commands.md` apply.

## Pictures of both apps

`tools/parity/pictures.sh <old checkout> <folder> [name prefix] [light|dark|narrow]` pictures the screens of `tools/parity/screens.json` in both apps, from the demo company, as Finn: `<name>-old-<look>.png`, `<name>-native-<look>.png` and `<name>-<look>.png` (old left, native right). Light and dark are 1440x900, narrow is 900x800 light, all at scale 2. It needs Node 24 and `HYPERIDLE_PG_BIN`; all screens take about three minutes, one screen under half a minute. Never commit the pictures.

A script of your own that needs a browser takes it from `launch` in `tools/parity/programs.mjs`, also a throwaway one. It is Playwright's own headless browser, and only one runs at a time: open more pages in it, never a second browser, and never start the installed Chrome. Create temporary folders with `temporaryFolder` and start programs with `startWatched` or `runWatched` from the same file.

`tools/prune-builds.sh <build folder>` removes our builds older than a day. Run it after merging a package.

Both apps are as of 7 January 2030 and nothing marks anything read, so the same screen gives the same pixels on every run. A screen you build gets its native steps in `screens.json`: `click`, `hover` and `wait` take an element's key, `type` a text, `press` a key, `scroll` `[x, y, dy]`. A `wait` must name something that is only there once the screen is loaded.

## Building

1. Write the check that proves the package first and see it fail for the right reason. Then build until it passes.
2. Simple, plain Rust. Use what exists before adding. No new dependency unless the task names it. No compatibility layer, no unused code, no comments that repeat the code.
3. Replace, never add beside: move every caller and delete the old way in the same package.
4. Touch only the files your task names. If you need another file, say so in your report.
5. For anything visible, look at the picture yourself, in light and dark, next to the old one. A debug build of `hyperidle-native`, built with `--features rune/tooling`, takes `--profile <dir> --snap out.png --tree out.json --size WxH --scale N --script steps.json`.
6. Run `cargo fmt --all --check`, `cargo check --locked --workspace --all-targets` and the tests of every crate you touched. Say exactly what ran and what it printed. Give every run a time limit (`perl -e 'alarm 600; exec @ARGV' cargo test ...`): a test that waits on itself otherwise hangs for hours. Never write a large message to a socket that the same thread reads.
7. Commit on the branch you were given, with a plain message that ends with the task id. Do not push, merge, or change task records.
8. Stop every process and delete every temporary folder you started. Never touch a running HyperIdle in `/Applications` or its data. Never print a key or token.

## Reviewing

You did not build it. Read the old code first and write down what the result must be, then read the change. Run it. For each point say whether it holds, with the evidence. Look for: a value, word or state that differs from the old app; a state the old app has and this lacks; a check that would pass even if the code were wrong; something added that nobody asked for; code that could be simpler.

Fix what you find, inside the files of the package, and commit it separately. Report anything larger instead of building it.

## Report

Plain words, short: what is there now, what proves it, what differs from the old app and why, what you could not settle.
