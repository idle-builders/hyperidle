# The order of the rebuild

The native app becomes the same application as today's: same look, same behaviour, same answers. Code may be built differently. Nothing new is added until that is reached.

Compared so far: 646 results of the old app. 128 are the same, 359 differ, 159 are missing. 69 things exist only in the native app. The reports were made by reading code, so each piece first confirms its rows against the running old app.

The owner agreed to this order on 25 December 2026.

One piece at a time. A piece is finished when every row it owns is `same`, every old test scenario it owns has a Rust test, and, for screens, old and native pictures of the same data in light and dark look the same.

## How a piece is built

1. The lead cuts the piece into small packages. Each has one result, its own files, the rows it closes and the check that proves it. Every piece and package is an idle task under T-hark8e.
2. Sonnet builds a package, check first.
3. Gemini Neon reviews it against the old code and the running old app, and fixes what it finds.
4. The lead reviews both, makes the last fixes, runs the checks, looks at the result, and merges the package into `rust`.
5. The package sets its rows to `same` in the reports, in the same change.

Two packages run at once only when they share no files. Builders and reviewers follow [packages.md](packages.md).

## Order

| # | Piece | Rows it owns |
|---|---|---|
| 1 | Side-by-side check: the demo company in both apps, the same requests sent to both servers, answers compared field by field, old answers kept as test data. Old and native screens pictured from the same data | the demo company of J45 |
| 2 | Design system: every colour, size, font, shadow and motion of the old app in light and dark, every shared part and icon, a page that shows them all, and a check that refuses raw values | A, B5, B6, F10, J3 |
| 3 | Window and sidebar: lists, bell, badges, addresses, back and forward, live updates | B1-4, B8-25, B33, B35, B36, B48, C5, D1-12, E1-6, E8-10, E39, E51, F32-34, J1, J2, J4 |
| 4 | Server rules | G, H, K1, K2, K4-6, K8, K9, E34, E35, F36, J25-28, J43, J47, J48, J51 |
| 5 | Agents: rights, model and effort, linked folders, connected services, waiting and steering, retries and notices, instructions | I, B37, B40, F20, F22, F23, F28, K3, K7, K12, K13, K16, J31, J40, J41 |
| 6 | Conversation | B31, C1-4, C6, C8-54, D41, D63-70, E44, F8, F47, F48 |
| 7 | Task | B34, D13-40, F59, F61, F62, F66 |
| 8 | Documents | E7, E11-33, E36-38, E40-43, E45, E46, E49, E50 |
| 9 | Review | B32, D42-62, E47, F50 |
| 10 | People, team, plugins, workflows, your own page | B7, F1-7, F9, F11-19, F21, F24-27, F29-31, F35, F37-46, F49, F52-58, F60, F64, F65, F67, F68 |
| 11 | Find, first start, huddle, dictation | B26-30, B38, B39, B41, C7, C55-61, F51, F63, J23, J24, J35, J36, J44 |
| 12 | Mac app: menu bar icon, menus, notifications, logs, error dialogs, hourly backups | B42-47, J5-14, J17-21, J29, J30, J32, J37-39, J46, J52 |
| 13 | Updates, release, hosting files, website | J22, J45, J53-61 |
| 14 | Walk through every screen and feature against the old app, then daily use on a signed build | all |
| 15 | Make the repo fast and hard to get wrong for the AI agents that write it: shared builds across worktrees, one check command, guards against repeated agent mistakes (T-668s2g) | none, not parity |

## What only the native app has

Stays, because the owner asked for it: creating or joining a workspace on first start, keep awake, start at login, active workspaces with Stop, repeating a change safely after a lost connection. There is no browser workspace and no move of old Electron data.

Stays as the one exception to the exact copy: shared sign-in. Each Mac is signed in on its own, a logout at the sign-in provider is honored, and a person is known by their account, not their email. In the old app a second Mac signs out the first, and a new email makes a new person.

Anything else a person can see that the old app does not have goes, with the piece that owns its screen. What nobody can see is code structure and may stay.

Wait until after the copy: opening links from outside the app, and speed and power work beyond matching the old app.
