# What agents got wrong here, and what stops it now (T-a9rb3x)

Seen while agents rebuilt this app, several at once. A check or a tool comes before a rule in a text: agents forget rules, not exit codes.

| Seen again and again | What stops it now |
| --- | --- |
| Database tests left out, a broken one unnoticed for days | `tools/check.sh` runs them unless only window code or docs changed; CI runs the same list (`tools/db-tests.sh`) |
| A script that ends well although a check failed | `check.sh` ends with 0 only if every step passed; missing test results are a failure |
| "All tests pass" without a run, or before the last edit | A full pass is recorded with its commit, base and whether the tree was clean; `tools/merge.sh` asks for a clean one |
| Nobody checks again after a rebase | The recorded pass names commit and base, so it no longer counts |
| Files changed while a check used them | `check.sh` compares the tree before and after |
| The one failure lost in thousands of lines | About 60 lines per failed step, and the path of the full log |
| Every agent sets its own variables, so results differ | `tools/env.sh` sets them for check, merge and pictures |
| Agents wait for each other's builds, or run each other's programs | `tools/worktree.sh`: a target folder each, libraries cloned where another worktree has the same `Cargo.lock`, own crates always compiled |
| The disk fills up | Idle build folders over 20 GB are cleared when a worktree is made; `check.sh` refuses to start under 8 GB |
| Programs, databases and folders left behind | `tools/test-limit.sh` ends a test program's processes, hosts and databases and removes its folder |
| macOS asks for the Keychain: a test program was rebuilt while an older run of it used a throwaway TLS key | `tools/test-limit.sh` starts each run from a hard link of its own |
| A test that hangs for hours | 900 seconds for a test program, a limit for every step of a check |
| Dozens of browsers | One browser at a time, from `tools/parity/programs.mjs` |
| Raw colours and text styles instead of tokens | `applications/native/tests/design_values.rs`; plain widths and heights are allowed |
| Rust or a library of another version | `rust-toolchain.toml`, and `--locked` in every command |
| CI red for reasons only CI has | Its database sorts as ours, and the page tests choose their own scroll bars |

## Left to people and reviewers

- **Behaviour changed or files touched outside the task; more built than asked.** Only a reader who knows the task sees it: a second agent, of another maker, and the lead.
- **A picture taken but not looked at.** The reviewer opens the pictures.
- **A turn ended while a run is still going.** That is in the hands of the program the agent runs in. `merge.sh` refuses without the result.
- **A shell in the wrong folder.** Check, merge and database scripts find their checkout by their own path; a plain `cargo` or `git` runs where the shell is.
