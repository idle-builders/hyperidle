# Security

Who may read and write what, how WebSocket topics are authorized, and where secrets live.

## Principal

The server authenticates each request in `crates/server/src/lib.rs`. The key determines the caller. A client cannot choose the caller by supplying a user ID.

## Trust mode

Authenticated requests carry an `X-API-Key` header. The identity provider’s token is used only to join.

- **Personal keys** stay on the Mac. The server stores their SHA-256 hashes in `users.key_hash` for a private workspace and in `device_sessions` for shared sign-ins.
- **An agent's own key** makes the caller that agent, the same way (`crates/server/src/user_edit.rs`). It lives only in the runner that holds the agent. `edit_user({ id: <agent>, key: "new" })` answers a fresh key once: the agent's owner may ask, or any person who shares a team with the agent if the agent has no owner. The newest key wins and any older one stops working, so the agent lives with the runner that asked last. A request with an agent's key may name the run it comes from in the `X-HyperIdle-Run` header (session, task, thread); the header is ignored on any other key. It becomes the action's `caller`; the actions check the task or thread, never the run.
- **The team key** — the deployment's `HYPERIDLE_API_KEY`, compared in constant time — makes the caller nobody yet. It is for what needs no person, such as a laptop's first start, which makes the one person and keeps the key it was called with as theirs. Of the actions it may only run `open_user`, which answers that there is no one yet; every other action is refused (`no_person`).
- **Joining** with `POST /api/join` checks the signed ID token for this client and identifies the person by issuer and subject. Each sign-in gets an independent key for the same person. `POST /api/auth/sign-out` revokes only the key on that request. The server checks it again on socket upgrade, subscriptions and event delivery.
- Any other key is refused.

There is no fallback to "the first human". The WebSocket at `/api/ws` is opened with the same header as every request. If the request includes an Origin, its host and port must match the request’s Host header.

## Thread access

`can_read_thread` (`crates/domain/src/access.rs`) — uses the current visibility of the host. Document access is resolved before applying the predicate.

| Scope | Host kinds | Visible iff |
|---|---|---|
| participant-scope | `user`, `agent` | actor is in `thread.members[]` |
| host-scope | `team`, `factory` | any signed-in principal |
| document | `document` | the actor can currently open the host document, even if already a participant |

A task's own thread is `team`-hosted. Posting to a host-scoped thread joins the actor to it in the same transaction. A `user`/`agent`-hosted thread refuses a non-member outright.

## Document access

`can_read_document` (`crates/domain/src/access.rs`) — uses the viewer and their owned agents as subjects. Ordinary user-scoped documents are private to those subjects. Team and factory documents are shared. Task and thread attachments and special slots follow the exceptions in this predicate.

## WS subscribe authorization

The server checks each subscription against the rules in `crates/server/src/visibility.rs`.

| Topic | Admitted iff |
|---|---|
| `conversations`, `documents`, `tasks`, `users`, `sessions:running` | any authenticated identity |
| `thread:<id>` | `can_read_thread` passes for that thread |
| `document:<id>` | `can_read_document` passes for that document |
| `user:<id>` | the subscriber's own id matches the topic id |
| `task:<id>` | any signed-in identity, no table read (tasks have no per-row ACL) |
| anything else | denied |

Delivery checks the key, and what its person may see, after the change and before each update. A thread or document no longer in sight gets one last update and the subscription ends; a private discussion is left out of `conversations` and `task:<id>`. An update names only its topic. Huddle signaling checks both peers. Existing peer-to-peer audio can continue after access changes.

## Secrets

| Kind | What | Protection |
|---|---|---|
| **Root secret** | `HYPERIDLE_API_KEY` | On a Mac, a file in the workspace's own folder that only you can read |
| **Joined-server key** | the person's own key for the shared server they joined | Mac Keychain only (`crates/profile`); never shown in the window |
| **Agent keys** | each agent's own key, held by the runner on the Mac | In the runner's own database on that Mac; the server keeps only the hash |

HyperIdle holds no model credential. A harness brings its own login; its key never passes through HyperIdle. Hiding a field from a GET response is not protection.

## Hard rules

1. **Read parity** — detail reads require the same authorization as the list. No read path is looser than its list path.
2. **Principal-only authorization** — a client-supplied identity header never grants access to another principal's data.
3. **No plaintext secret** — no managed secret is persisted or logged in plaintext.
4. **No over-restriction** — host-scoped resources remain readable per host visibility; tightening a team-readable thread is as much a defect as leaking a DM.
