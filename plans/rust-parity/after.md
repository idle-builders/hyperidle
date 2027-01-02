# After the exact copy

What the comparison left behind: faults of the old app that were copied on purpose, differences kept on purpose, what only hands can test, and the test on several computers. The owner decides what of the first list is changed, and when.

## Faults of the old app, copied

**Loses or blocks work**
- Editing a Markdown document drops its pictures.
- An `[ ]` item in a mixed list gains one more bullet with every save.
- Apply can overwrite what is being typed. Typing on a checkbox that is redrawn keeps only the first letter.
- A failed refresh of a document drops an unsent reply. A comment box stays blocked after a dropped connection.
- The window stays blank if the sidebar's first read gets no answer.
- MCP servers of a plugin never reach an agent's session.

**Shows the wrong thing**
- A conversation scrolls to the newest message only when a new sender's block, a task or a document arrives. A message that joins the last block (same sender, within minutes) stays below the edge, your own too (`Thread.tsx:440`). Session 8 saw 125 of 240.
- The bell keeps its number when a message was marked read somewhere else.
- "waiting for X to respond" stays after Stop. Find shows texts of removed workflows and plugins.
- `@` with an id instead of a name, "Nobody" as a summary.
- The card covers the line "2 comments". The link box hides behind a format bar of two lines.
- The example on a team page sends an empty person.

## Different on purpose

- Undo in the message box goes back a run of typing at a time, and word keys, Control+O and Control+T act as in a Mac text field.
- The app keeps whole letters in initials, quotes, titles and search highlights. The server cuts search results and the runner cuts failure reasons between Unicode code points.
- A time that is missing or broken shows nothing, not "Invalid Date" or "NaN weeks ago", and what was just saved reads "just now".
- A workflow takes hours 0–23 and minutes 0–59. A bare hour means minute zero. Cron fields reject out-of-range numbers, backwards ranges and names outside the weekday field.
- Leaving and joining a huddle quickly connects. Return with unfinished Japanese letters does not send. What is typed while a document is being saved is kept.
- People write in one document together: each sees the others' typing as it happens, and on the same line the last editor wins. Readers see it about a second after it settles. "Someone else saved this document" is gone for text documents; app pages keep it. Undo takes back only one's own changes. Writers see each other's cursors with their names.
- Dictation details (C61), look and 24 hours of the time picker (WF19), a whole emoji is kept (DO77).
- A parent task is finished together with its last part. The list of people refreshes when a program makes an agent.
- Sign-in refuses EdDSA tokens. Limits against strangers: 30 seconds for a request's head, 8 seconds to open the live connection, 4 MB of repeated link text, 2 MB waiting for a live connection that does not read.
- Writing a document together: when two people change the same table at once, which row or column is which is read from the texts, and a few cases cannot be told. A cell edit can then land in the row beside it: a row added next to one it resembles, where the name stands in a later column behind repeating ones (`A|Open|Alice|10` beside a new `A|Open|Chris|10`, while Alice turns to `Done`); a renamed row beside a new one that fits as well. Rows swapped while the other adds a column can show twice; a moved column counts as removed and added. `columns_are_matched_over_the_whole_table` and the random table test in `crates/editor/src/merge.rs` hold what is sure. Where one side's change turns loose lines of dashes (`|---|---|`, several in a row) into a table or back, a line can show twice or the other's change to it can go: once in about a million made-up texts (`a_new_word_never_goes` in `crates/editor/tests/code_blocks.rs`).
- The live connection refuses foreign web pages. A server on this computer without sign-in answers only to its own name, unless `HYPERIDLE_TRUST_PROXY=true`.
- Stopping the server does not wait for requests that were sent only in part.
- An install keeps what the plugin declares and the names of its MCP servers, not its files. Restore gives what was installed, also when a folder was changed or deleted since (the recorded cases "restore when the install folder lost the part", "restore when the source part is gone", "restore a schedule that is no schedule").
- So a plugin installed from a link to a folder can be restored, and a link inside a plugin now works for restore and for the list of MCP servers ("install from a link to a folder", "links inside the plugin").
- "no longer declares … under" names the install, not a folder ("restore a removed workflow"). There is no install folder to install from again ("reinstall from the install's own folder").
- A plugin whose declarations and MCP server names come to more than 32 MiB is refused.
- On Linux, names outside ASCII are written as `xn--`. The website shows `<team>`.
- The server no longer copies JavaScript details: a wrong type is the only problem of its value, unknown keys are named in alphabetical order, task token totals add whole numbers only, a made-up page cursor with an offset of 16 hours or more or a year before 1 gives an empty page, and `@claude/<discipline>` keeps vowel signs.

## Only hands can test

- A huddle between two Macs with real microphones and on two networks. Since macOS 15 the system asks an app before it may reach devices on the local network; look at what it asks for ours. Sign-in with a real Auth0 or Zitadel, and the saved passwords.
- A press on a Mac notice of the signed app (NO15), a double click on the menu bar icon (MC9), logging out, shutting down, start at login.
- The pointer over a live review page (RV44), VoiceOver, Japanese and dead keys, trackpad and ⇧ wheel, the speed of a drag and its picture (SH79), pasting from and into other Mac apps.
- Workflows on a schedule or an event and plugins, from the packaged app, with real agents.
- An agent runner on Linux with a real agent.

## The test on several computers

1. **A signed app.** Once, in a terminal: `xcrun notarytool store-credentials hyperidle-release`. Then `tools/app-mac/release.sh` with `NOTARY_PROFILE=hyperidle-release` and `SIGN_IDENTITY` ([release-by-hand.md](release-by-hand.md)).
2. **A server.** The Docker image or the Mac service, [self-hosting](../../docs/deployment/self-hosting.md).
3. **Sign-in.** An OpenID provider with a native client whose redirect is `http://127.0.0.1:52817/callback`, same page, "Provider setup".
4. **Two Macs** with Apple silicon: install, join the same workspace, one agent on each. Then a day of ordinary work: messages and tasks both ways, a review, a document edited on both, a huddle, one Mac asleep or without network for an hour, an agent moved to the other Mac, the server restarted.
5. With a server of two copies: update it during a huddle between two Macs, first on one network, then on two.
6. Look at the memory of window, server and runner in the morning and in the evening, and at `logs/server.log`.

### Done without hands, 2026-12-31

Two Macs (macOS 15.7 and 26.5) on one network, unsigned builds, a server of two copies on the first ([how](../../docs/guides/developer/testing.md#two-macs)):

- **Writing at once**, 4 minutes with two rolling updates, two copies killed and 20 s without a line: 782 messages and 391 document lines, all there once and in order. Seen on the other Mac after under 0.1 s; live again 0.3 s after an update.
- **The app** joined in 2 s on each Mac and came back by itself after every cut and a full restart of the server.
- **Agents** (real Claude Code): one per Mac, each ran on its owner's Mac and answered once, also with a rolling update, a killed copy and 15 s without a line during the run. A team's agent moved to the other Mac with the default runner, kept the conversation, and answered a message sent while that Mac was off 8 s after its start.
- **One person on both Macs**: only one runs the agent; **Move here** works both ways. A run cut off by the move ends as stopped and is not started again on the new Mac, as in the old app.
- **A call** with tones, 2 minutes: connected in 1 to 4 s, no measured gap over 1.5 s during an update, a killed copy and 6 s without a line.

Once a whole joined copy vanished on the second Mac, 12 ms after the agent that had started it ended. Most likely T3 Code killed it: a small detached program without HyperIdle, started the same way, was gone after the same two-minute stop, and one without T3 Code's marks was not. We found no HyperIdle code that kills host, runner and database together. The exact case was not repeated.

Still open from the list above: the signed app, a real sign-in service, two networks, real microphones, the windows side by side, an hour asleep, a whole day.
