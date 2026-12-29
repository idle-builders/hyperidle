# UI design

The Mac app (`applications/native`) draws with Rune. WebKit runs app pages, live previews and huddle audio. The document editor is `crates/editor`, storing Markdown. Design intent lives in
`plans/design-restart/information-architecture.md`.

## Files

- `src/route.rs` — the page addresses (see [navigation.md](navigation.md)).
- One file per screen: `sidebar.rs`, `find.rs`, `reader.rs` (a thread), `review.rs`,
  `work.rs` (a task), `knowledge.rs` (a document), `people.rs` (a person or a team), `plugins.rs`,
  `workflows.rs`, `start.rs` (first start). Shared pieces sit beside them: `composer.rs`,
  `timeline.rs`, and the parts in `src/design/`.
- What a screen works out from data — lists, words, order — is in a plain file beside it
  (`sidebar_lists.rs`, …), with its tests in a `*_tests.rs` file next to it.

## Tokens and the skin

- `src/design/tokens.rs` defines the theme, tested against `tokens.tsv`. `tests/design_values.rs` checks the UI for raw colours, text styles, spacing, radii, line widths, shadows and blur.
- One skin, Paper, in light and dark. Each viewer picks Light, Dark or Like this computer on their
  own page; the choice is saved on this Mac, with the workspace's profile.

## Reading and writing data

- `api.rs` and `transport.rs` — post to `/api/actions/<name>` with the API key.
- A screen asks again when one of its topics is nudged. There is no cache: each screen asks for
  what it shows.
- `live.rs` — one WebSocket for the whole app. Topics: `conversations`, `tasks`, `documents`,
  `users`, `sessions:running`, `thread:<id>`, `task:<id>`, `document:<id>`, `user:<id>`. After a
  dropped connection every screen asks again.
- No made-up data in production code.

## Tests

Tests sit beside the files they test and drive the screens with Rune's test runtime against a
scripted server. How tests are written: [testing](../guides/developer/testing.md).
