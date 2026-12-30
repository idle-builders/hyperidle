# One design for the whole app (T-j5nk4e, 2026-12-29)

The owner: "we are not limited by the structure of the libraries anymore … you can reason what shape makes most sense for us. And optimize application structures as one complete … cross review this with codex. And where you both agree refactor further." Behaviour for people and agents stays the same.

Codex and Claude reviewed the app apart from each other; the lead joined the lists, checked the claims in the code, and Codex challenged the result. This is what both agree on.

**The outline stays:** window, host, server, runner and PostgreSQL as separate programs, HTTP and JSON between them (a request with its key check takes 0.23 ms), durable rows as the truth and live events as hints. What goes is repeated work: measured in a debug build, a send beside four readers took 407 ms and 8 ms once they had their own connection; one message costs 24 statements with nobody connected and 224 with 50 sockets; five idle agents cost 12 requests per look.

## Agreed, in this order

All of it is on `rust` except **A**, which waits for the database client (T-ywmedm, the owner decides); the server reads on two connections already, with today's client. What became of the runner's inbox read: it stays one read of the profile, two queries. An update names only its topic.

| Task | What | Conditions |
|---|---|---|
| T-rfsj72 | **B** newest message per conversation through the index, not by sorting all of them | order `created_at DESC, id DESC`; deleted messages; conversations without one |
| | **C** titles and visibility from the conversation row already read; an inserted message returned by its INSERT | visibility before the limit; document and ownership checks; replies to a repeated send; review and task effects |
| | **D** one read per list for all events of one drain; "again" while a read runs, not a second one | also after a failed read; results of an old screen or person are dropped |
| T-bmjq6v | **H** one client for calling actions, in window and runner; the tool call without a blocking hop | with our HTTP client (T-p3bkmp) |
| T-x3t5we | **A** two read-only connections beside the one that writes | with libpq (T-ywmedm); traps below |
| T-82y8kk | **F** no SQL that only formats our own clock; **J** one runtime, one owner of admission and ownership | comparisons against database deadlines keep the database's time; session records, tool calls and clean-up still progress during a blocking call |
| T-x6wfkp | **I** the key in the request's head instead of a ticket; events carry topic and id; what a person may see is asked once per person and event. **E** the runner reads the inbox of the agent a wake names | with our WebSocket (T-aphry6); traps below |
| T-qretk2 | **G** one wrapper around writing actions; **L** shared profile parsing and helpers, test-only paths out; repeated input checks into one style, bit by bit | with the server without axum (T-wwt26z) |

**Traps for A:** a read begun after a commit, an event or a nudge must see it. An answer made of several queries runs in one repeatable-read snapshot. `stop_session`, clean-up, `mark_read`, session usage, clocks and every locking query belong to the writing connection, though some take a read lock today. A sensitive write checks the key again inside its transaction. `search_path` on every connection. 20 connections are allowed locally. Row and advisory locks stay: two servers may write.

**Traps for I:** the key is still checked for each key and event: a second server or a change made in the database itself sends no broadcast, and a queued event can come before the notice that a key ended (`tests/server/huddles.rs`). Only the question what a person may see is shared. A window subscribes, waits for the answer, then reads.

**Traps for E:** merged wakes keep every agent's id; a full look at start, after a reconnect and every 30 seconds whatever else happens; checks while runs are active, three strikes per row, retries, reports and clean-up do not depend on inbox traffic.

## Not now, both agree

- The server in plain blocking code: libpq serves both kinds of callers.
- One socket for all agents, one tool server for all runs: they mix the rights of several keys.
- Single rows instead of lists in a window, batched inbox inserts, the host's loop, one registry for a window's reads: measure again after the steps above.
- One identity check instead of three around a change in the window: only once the server itself refuses a key of somebody else.

## Not agreed

**The runner's queue without leases.** The lead saw that a lock already allows one runner per database. Codex showed that the lock goes when its connection is lost while the process and its agents live on; then only the leases stand in the way of a second runner. They stay. T-82y8kk adds the tests for a lost lock.

## For the owner

- An app that is not updated would lose live updates after T-x6wfkp. Releases start fresh, so nobody has one: a clean break is planned.
- The Helm chart offers several copies of the server, but live events and "who is connected" live in one process's memory. Say "always one" and take the setting out?
- A runner without PostgreSQL (a file instead) would save about 40–50 MB of memory on a computer that only runs agents. Not now: ask again after T-82y8kk.
