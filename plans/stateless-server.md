# A server that keeps nothing to itself

The owner, 2026-12-30: the company server runs in Kubernetes and needs rolling updates, so live updates, huddles and installed plugins must survive one. Every rolling update runs two copies side by side; "always one copy" is rejected.

**Status:** challenged by Codex on 2026-12-30, its points taken in. The owner agreed on 2026-12-30 to the size, huddles included, and to a pause for updates that remove or rename something in the database. Being built (T-p8efg9).

## What one copy keeps today

| What | Where | With two copies, or a replaced one |
|---|---|---|
| Who is connected and what they follow | `live.rs`, `Open` | a change reaches only the people at the copy that made it |
| Online status (`runnerConnected`) | `Inbox::add_presence` | wrong for everybody at the other copy |
| Huddle setup between two people | `delivery.rs`, `Command::Signal` | lost if they are at different copies |
| Running huddles | `end_abandoned_huddles` at every start | a copy that starts ends all of them |
| | `leave_huddles` when a connection drops | whoever moves to another copy is taken out at once |
| Files of installed plugins | a folder, `PluginStorage` | gone with the copy; restore then fails |
| Ending the connections of a key that was revoked or signed out | `Inbox::revoke` | a quiet connection at the other copy stays open; it is told nothing, but still counts as online |
| "There is work" for event delivery | `Inbox::ready` | found by the other copy within 30 seconds; harmless |
| Sign-in keys of the provider | `join.rs`, `KeyCache` | fetched again; harmless |

Already safe: messages, tasks, workflow clock and event delivery (rows are claimed in the database), repeated sends (`write_receipts`).

## The shape

PostgreSQL is the only thing the copies share. No Redis, no message broker, no sticky sessions, no shared disk, no new package.

1. **Live updates.** A change is announced with `NOTIFY` inside the transaction that makes it, so it goes out exactly when the change is committed. Today many places announce after the commit; each moves. Every copy listens on a connection of its own and puts what it hears into its delivery queue; its own changes come the same way. An announcement is a topic and a conversation id, below 8,000 bytes, on a channel named after the schema's number, as tenants may share a database. A copy that loses its listening connection ends, as with any lost database connection today; its clients connect elsewhere and read again. A revoked key is announced too, so that every copy ends its quiet connections.
2. **Online status.** One row per copy and person: whether one of the connections is a runner, and until when it holds. Renewed in one statement every 10 seconds, good for 30, on the database's clock. Removed when a copy stops; a killed copy's rows run out. A list of people costs one more join, not one question per person.
3. **Huddles.**
   - The window keeps the call and its sound when the live connection drops. Today it ends the call at once (`shown.rs`, `huddle_dropped`), as the old app did.
   - A window says which call it is in, and says so again after connecting anew. Another window or a runner of the same person does not keep a dead caller in the call.
   - Who has given no sign for about 75 seconds is taken out, by one sweep that replaces the clean-up at start and the one on disconnect. The button to leave works at once.
   - Setup messages may be 1 MiB: a short-lived row, and its id in the announcement. A lost one is not repeated; after connecting anew, two people without a working link make a new one. Healthy links are left alone.
4. **Plugins.** After an install only two things are read from the files: what the plugin declares, for restore, and the names of its tool servers. Those are stored with the install; the folder and its setting go, on the Mac too. What is installed today is read in once, before the folder's column goes.
5. **Stopping.** Not ready first, then live connections closed, running requests finished within the 20 seconds of today, rows of point 2 removed.
6. **Chart.** Two copies by default; a new one is ready before an old one stops; no `/data`. PostgreSQL needs four connections per copy. A pooler in between must keep sessions.

## The database's shape during an update

The old copy works on beside the new one after the new one's migration. An update that changes nothing or only adds rolls; one that removes or renames stops all old copies first and has a pause. Each server holds a shared lock in the database for as long as it runs. A migration not marked as only adding needs that lock alone, so it refuses to run while an old server is up. Unmarked is the default. The very first update to this design is such a pause.

## Packages

| | Part | Added lines, without tests (Codex's estimate) |
|---|---|---|
| 1 | The lock for migrations | 70–110 |
| 2 | Plugins without files | 90–150 |
| 3 | Announcements through the database, revoked keys | 170–240 |
| 4 | Online status, who is still in a call | 140–210 |
| 5 | Call setup across copies, sound that survives | 230–330 |
| 6 | Stopping and the chart | 40–70 |

Together 740–1,110, and 200–350 of tests.

## Proof

Two real server programs on one database, both replaced one after the other under steady sending, with a huddle running, windows and a runner connected, and a plugin restored afterwards. Then the same on a throwaway cluster with the real image. A copy killed without warning as well. Sound in both directions is measured, during a running call and during its setup. Speed of sending is compared with today, as PostgreSQL lets announcing transactions commit one after the other.
