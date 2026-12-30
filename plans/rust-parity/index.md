# Old app and native app, compared

The native app must be the same application as today's: the same screens, words, features, rules and answers. Only the code may be built differently, to suit Rust and Rune. This folder lists every result the old app gives and whether the native app gives it too.

Reference: the old app at `33b22b39c` on `main`.

## One row per result

| Column | What it holds |
|---|---|
| # | Area letter and number, such as `C12`. Never renumbered |
| Result | What a person, an agent or a caller gets from the old app, in plain words |
| Old | `file:line` in the old app |
| Native | `file:line` in the native app, or `none` |
| Verdict | `same`, `differs`, `missing` or `extra` (only in the native app) |
| What differs | The exact difference: words, order, limits, default, state. Empty for `same` |
| Weight | `high` a person cannot do something, or data or access is wrong · `medium` it works in another way or looks different · `low` detail |

A verdict of `same` means both sides were read down to the condition, limit and wording. A file, function or test with a matching name proves nothing. What could not be settled by reading is marked `unsure` with the reason.

After the results, each area lists every old test scenario with the Rust test that covers the same scenario, or `none`.

## Differences the owner asked for

These are `extra` and stay: the first-start screen for creating or joining a workspace, keep awake, start at login, the list of active workspaces with Stop, keeping a change safe to repeat after a lost connection, no browser workspace, no move of old Electron data.

## Reports

`a` to `j` cover one area each. `k-rest.md` covers old code and tests the first ten did not name. `l-same-recheck.md` tests every `same` verdict again; where it disagrees, it wins. `plan.md` gives every gap to one piece of the rebuild. `after.md` lists the copied faults, what differs on purpose and the test on several computers. `release-by-hand.md` lists manual checks for the first release candidates and stable release.
