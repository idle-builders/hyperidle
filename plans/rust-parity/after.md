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
- "Invalid Date", "NaN weeks ago", "just now ago", `@` with an id instead of a name, "Nobody" as a summary, `Z�` for an emoji's initials.
- The card covers the line "2 comments". The link box hides behind a format bar of two lines.
- The example on a team page sends an empty person.

## Different on purpose

- Leaving and joining a huddle quickly connects. Return with unfinished Japanese letters does not send. What is typed while a document is being saved is kept.
- Dictation details (C61), look and 24 hours of the time picker (WF19), an emoji cut in two is kept (DO77).
- A parent task is finished together with its last part. The list of people refreshes when a program makes an agent.
- Sign-in refuses EdDSA tokens. Limits against strangers: 30 seconds for a request's head, 8 seconds to open the live connection, 4 MB of repeated link text, 2 MB waiting for a live connection that does not read.
- The live connection refuses foreign web pages. A server on this computer without sign-in answers only to its own name, unless `HYPERIDLE_TRUST_PROXY=true`.
- Stopping the server does not wait for requests that were sent only in part.
- An install keeps what the plugin declares and the names of its MCP servers, not its files. Restore gives what was installed, also when a folder was changed or deleted since (the recorded cases "restore when the install folder lost the part", "restore when the source part is gone", "restore a schedule that is no schedule").
- So a plugin installed from a link to a folder can be restored, and a link inside a plugin now works for restore and for the list of MCP servers ("install from a link to a folder", "links inside the plugin").
- "no longer declares … under" names the install, not a folder ("restore a removed workflow"). There is no install folder to install from again ("reinstall from the install's own folder").
- A plugin whose declarations and MCP server names come to more than 32 MiB is refused.
- On Linux, names outside ASCII are written as `xn--`. The website shows `<team>`.

## Only hands can test

- A huddle between two Macs; sign-in with a real Auth0 or Zitadel, and the saved passwords.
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
