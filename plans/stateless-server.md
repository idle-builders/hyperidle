# A server that keeps nothing to itself

The owner, 2026-12-30: the company server runs in Kubernetes and needs rolling updates, so live updates, huddles and installed plugins must survive one. Every rolling update runs two copies side by side; "always one copy" is rejected.

**Status:** draft, being challenged by Codex. Built after the switch to `libpq`.

## What one copy keeps today

| What | Where | With two copies, or a replaced one |
|---|---|---|
| Who is connected and what they follow | `live.rs`, `Open` | a change reaches only the people at the copy that made it |
| Online status (`runnerConnected`) | `Inbox::add_presence` | wrong for everybody at the other copy |
| Huddle setup between two people | `delivery.rs`, `Command::Signal` | lost if they are at different copies |
| Running huddles | `end_abandoned_huddles` at every start | a copy that starts ends all of them |
| | `leave_huddles` when a connection drops | whoever moves to another copy is taken out at once |
| Files of installed plugins | a folder, `PluginStorage` | gone with the copy; restore then fails |
| "There is work" for event delivery | `Inbox::ready` | found by the other copy within 30 seconds; harmless |
| Sign-in keys of the provider | `join.rs`, `KeyCache` | fetched again; harmless |

Already safe: messages, tasks, workflow clock and event delivery (rows are claimed in the database), repeated sends (`write_receipts`).

## The shape

PostgreSQL is the only thing the copies share. No Redis, no message broker, no sticky sessions, no shared disk.

1. **Live updates.** A change is announced with PostgreSQL's `NOTIFY`, and every copy listens on one connection and hands it to its own people. One path: a copy's own changes come back the same way. The channel carries the schema's name, since tenants may share a database. An announcement stays what it is today, a topic and a conversation id, no content; who may see it is still asked at each copy. Sent inside the transaction, it goes out exactly when the change is committed and cannot be lost between the two.
2. **Online status.** A table of open connections: copy, person, window or runner, last sign of life. A copy renews its rows and removes them when it stops; rows of a copy that died run out.
3. **Huddles.** Setup messages go through the database too, since `NOTIFY` takes at most 8,000 bytes: a short-lived row, and its id in the announcement. Nobody is taken out of a huddle because a connection dropped; they are when they have had no connection at any copy for a short while. That replaces the clean-up at start. Leaving with the button stays immediate.
4. **Plugin files.** Stored in the database with the install, written in the same transaction. The folder and its setting go, on the Mac too.
5. **Stopping.** A copy that is told to stop says it is not ready, finishes its requests and closes its live connections; windows and runners connect elsewhere and read again what they missed, as they do today after a lost connection.
6. **Chart.** `replicaCount` stays, two by default; a new copy is ready before an old one stops; no `/data` volume.

## Open: the database's shape during an update

The old copy works on beside the new one after the new one's migration. A migration that removes or renames something breaks the old copy for those seconds. The repository's rule is "migrations are always full and destructive". The owner decides how the two go together.

## Proof

Two real server programs on one database, both replaced one after the other under steady sending, with a huddle running, windows and a runner connected, and a plugin restored afterwards. Then the same on a throwaway cluster with the real image. A copy killed without warning as well.
