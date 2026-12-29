1. Keep Tokio for network I/O, timers, child pipes, signals, cancellation and tests on both systems.
2. Give each libpq connection one owner, a bounded queue and an exclusive transaction lease.
3. Use httparse for heads, one HTTP/1.1 framing layer and one WebSocket codec for both systems.
4. Put Mac Network.framework and Linux OpenSSL behind one byte-stream interface. No NSURLSession in runner.
5. Keep libpq responsible for PostgreSQL TLS. Ship TLS-enabled libpq where remote DB access is supported.
6. Count live sockets as visible apps + runners + distinct agent keys per runner, even when nobody is typing.
7. Bound handshakes, outstanding data, database work and drains separately. Never dedicate a thread to each idle peer.
8. Cancel abandoned reads, finish accepted MCP calls and settle writes under their original receipt keys.
9. The protocol and DB change is roughly 9–15k touched lines. Removing Tokio adds roughly 10–17k.
10. Target 72 Mac packages and 19 Linux packages with direct system bindings, conditional on parity. No code or tests run in the repo.

## 1. Architecture

Read rust at 80cd85231bf548909cee071763ca3bb37fb36dfe. Latest scope includes both server and runner on Linux arm64 and Apple silicon, others Mac only. Counts are observations or explicit models. No load measurements, builds or test results. Estimates count new or edited lines once, including tests, excluding mass deletions and the already assigned signing, hashing and sorting work.

### How much work actually depends on the runtime

Static matches across crates and applications including tests. 6,576 lines in 135 files have an async function, await or tokio path. Imports hide some calls, especially signal and channel creation. Most DB awaits still need suspension with a single connection owner.

|Area|async fn|await|spawn|join!|test|select!|sleep|timeout prefix|
|---|---:|---:|---:|---:|---:|---:|---:|---:|
|server|353|4543|171|39|44|8|19|41|
|runner|138|695|71|4|80|13|51|27|
|Connect|24|123|8|0|9|1|1|0|
|host|1|8|0|0|0|1|2|1|
|native|0|1|0|0|0|1|0|0|
|parity|3|23|3|2|0|1|1|0|

- Server main.rs:228–275 races SIGTERM, SIGINT, parent pipe, DB driver, listener, workflow, delivery and cleanup. Four oneshots and a 20s parallel drain. Keep PID 1 signal handling in Docker. Track upgraded sockets independently. clock.rs uses an absolute schedule, events.rs wakes on notification. tests/server/clock.rs:344 has paused time and six advances. Keep test-util dev-only. actions.rs uses shared read locks and exclusive transactions, plus spawn_blocking for files. Moving blocking SQL into these futures can stall every worker.
- live.rs:20–46, 157–end multiplexes frames, revocation, updates and huddle signals, three broadcast rings of 128. Subscription sequence, visibility and presence guard matter. On lag recheck revocations, preserve distinct signal/update behavior. A pending send before select can delay revocation. Keep partial output offsets in the connection and give writes a deadline. Recheck authorization before sending queued private data.
- Runner main.rs:72–200 has a current-thread control loop, SIGTERM/INT/USR1, Unix datagrams, parent loss, update check, wakeups and tick. Worker owns a separate runtime, synchronous bookkeeping, leases, notices, cleanup, cancellation and writeback. worker.rs:1351 stops live tasks, collects completed turns first, records shutdown, cancels active work, collects again and flushes or retires. cancel.rs uses watch, weak children and unconstrained waiting to observe cancellation even at exhausted cooperative budget.
- runner/lib.rs:440–535, 627, 754–935, 1048 uses Unix waitid without reaping early, process groups, kill on drop, TERM then bounded grace shortened on quit, KILL and wait including helper. Drain stderr concurrently, maintain separate stdin writer and stdout reader, stop a wedged pipe. Preserve ordering on both OSes, including a helper inheriting a pipe. Bridge stops even during body upload and has 3s drain. Its separate call task at line 138 deliberately survives client departure.
- Connect lib.rs:215–260 races the fixed callback listener, 300s and one validated browser reply. Dropping the attempt must immediately release the port. Host lib.rs:877 checks stop every 100ms plus absolute readiness deadlines. Native join.rs:148 races cancellation on a current-thread runtime. Native live.rs already uses one blocking background thread with 50ms reads and a 30s ping. Leave synchronous UI APIs intact. Parity runs concurrent requests and joins. Do not count 253 spawn paths as production tasks.

### Concurrency and alternatives

Runner worker/live.rs:47–95 creates one users socket and one per distinct agent ID, each with its own credential. Native live.rs multiplexes current topics on one Socket. Server ticket cap 1,000 and TTL 60s apply to unused tickets, not established sockets. No fleet telemetry. Ten people with one app and one runner each plus two keys each imply 40 sockets. 200 with that mix imply 800, 300 with three keys imply 1,500. Add reconnect overlap, idle HTTP, DB, pipes and loopback MCP per active turn on its runner. Measure descriptor limits in the actual service. Do not merge identities to reduce counts.

|Design|Best implementation|Cost and failure modes|
|---|---|---|
|Async throughout|Tokio per socket, bounded channels, connect/read/write deadlines, libpq nonblocking connect/poll/flush/consume via AsyncFd and drain every result.|Roughly 10–17k overall. Efficient idle waits. Correct readiness clearing, full-duplex flush and cancellation during transaction teardown are delicate. DNS and files still need workers.|
|Blocking std only|Dedicated acceptor and bounded HTTP workers. One socket owner per live peer with finite poll plus wake pipe for outbound work, independent reader/writer for child pipes, signal waiter, timer queue, cancellation flags and joins. Cap admissions separately.|Roughly 19–32k overall. At an assumed 2 MiB stack reservation, 800 threads reserve 1.56 GiB, 1,500 reserve 2.93 GiB, twice that with split readers. Reservation differs from RSS. Thread limits, lock inversion, orphaned waits, missed wakes and pipe deadlock matter more. A fixed pool starves when idle peers occupy it. Polling every 50ms gives 16,000 wake opportunities/s at 800. kqueue plus epoll would recreate the reactor.|
|Recommended mixed|Tokio owns socket and process lifetimes. Dedicated blocking libpq owner per connection, bounded command queue with async oneshot replies or sync wait from outside runtime. Keep existing blocking UI and worker surfaces.|9–15k overall. At a proposed 16 KiB idle buffer, 800 peers use 12.5 MiB of buffers plus tasks, kernel, TLS and topics. Lazy body buffers and an aggregate budget are essential. A single owner serializes reads that the current driver can pipeline. Measure queue latency before adding connections.|

Cap pre-auth sockets, headers, body bytes and queued writes separately. Start with 10s total headers, 30s HTTP idle, 10s stalled write and route-specific body and execution deadlines, then tune against real long polls and proxy traffic. A byte arriving periodically must not reset the whole deadline. Use one outstanding request per connection, retain bounded lookahead. Race cancellation with a continuously owned read buffer and the handler. Reset/write failure ends delivery. EOF can be a valid half-close after a full request, so allow its reply and bound work by deadline. Do not consume a pipelined request as a disconnect probe. For WS use ping/pong and close stale peers. Runner already uses 5s connect, 30s ping, 1–30s retry. Avoid losing partial frames to select. On shutdown stop admission, signal tasks, close WS, drain accepted work, abort remaining I/O at the existing bound and close worker queues. Aborting a task does not terminate a running blocking call.

Skip abandoned queued reads. For in-flight SQL keep the connection leased through cancellation, all results and rollback. A separate cancel handle needs a generation check so it never cancels the next query. Set DB execution limits and use socket/connection deadlines, discard a stuck connection. A synchronous PQexec cannot promise a hard drain under a dead network. If the stall test fails use nonblocking libpq poll with a wake fd inside that owner. Never assume a disconnected COMMIT failed. Keep receipt lookup, event delivery and rollback semantics.

### Independently mergeable steps

Each row is a whole change with its own callers and tests. Require tools/check.sh and cross-target suites on each, compare raw traffic against an independent peer, and run the existing parity corpus before and after. These are validation instructions, not passes.

1. Record wire, shutdown, proxy, receipt and contention cases with current binaries, add strict heads/framing in use by the isolated Connect callback and MCP bridge. 1.1–1.9k. Exercise Claude and Codex, duplicate query keys, cancellation, hung upload and immediate rebind.
2. Add system TLS adapters and shared client, migrate all blocking and async HTTP calls including URL/form handling, leave old server as peer. 2.1–3.6k. Check custom CA, IP/SNI, deadlines, partial bodies, offline startup and lost write replies. Keep native-tls in tests and DB until replaced.
3. Move both live clients together to a shared codec. 1.1–1.8k. Split every header and frame boundary, interleave controls, rotate keys and verify backlog recovery against Axum.
4. Replace remaining routers, extractors, errors and upgrade, migrate fixtures and parity requests, release old HTTP and WS trees. 1.9–3.1k. Test proxy upgrade, revocation while stalled, half-close, 1,500 idle plus churn, RSS, CPU, p99 and SIGTERM.
5. Package libpq on both, move storage, runner and server together and delete all three PG drivers. 2.5–4k. Verify startup, backup/restore, SQLSTATE, typed NULL, arrays, bytea, prepared statements, rollback, concurrent leases, lost connection and TLS matrix. Keep server on its existing driver until packaging and trust pass.
6. Replace TLS fixtures and remaining Keychain bindings, prune flags, recount. 0.4–0.8k. Confirm existing Keychain entries and old identities. For Linux tests replace the server test's Connect sign_out dependency with a raw peer and retain the end-to-end Connect case on Mac. Keep an independent TLS peer in tests.

## 2. HTTP contract

Keep httparse 1.10.1 for zero-copy request/response heads and chunk size help, 3,097 source lines, no children. A hand scanner saves one package for perhaps 300–600 lines plus long-term differential tests of hostile delimiters, partial reads and proxy disagreements. The parser alone does not enforce framing. Follow [HTTP/1.1](https://www.rfc-editor.org/rfc/rfc9112.html) and [WebSocket](https://www.rfc-editor.org/rfc/rfc6455.html).

- Server accepts HTTP/1.1 origin form, GET, HEAD corresponding to GET, POST, explicit unsupported-method behavior. Support HTTP/1.0 close for existing reverse proxies if observed. Require exactly one valid Host on 1.1, strict CRLF, no folding, whitespace before colon or ambiguous lengths. Bound field count and bytes. Tokenize Connection and Upgrade case-insensitively. Reject CL plus TE, repeated lengths and unsupported transfer codings and close. Handle exact lengths, chunked data including bounded extensions/trailers, premature EOF and no-body responses. Requests without framing have no body. Handle 100-continue after admission or explicitly reject expectations. Emit Content-Length and ordered keep-alive or close. No HTTP/2 on backend, forward proxy, CONNECT or server push required.
- Preserve root health, nested API, auth before protected fallback, stripped Allow, existing JSON failures, no-store, X-API-Key, bearer, write key and trusted X-Forwarded-For policy. Preserve percent escapes, IPv6, base prefix, form plus and repeated query pairs. Connect browser GET /callback requires single matching state and unique code or provider error. No general browser front end implied.
- MCP loopback POST /api/mcp/{token}, guard Host and optional Origin before body, 4 MiB, JSON-RPC version header 2025-06-18 or 2025-11-25, bodyless 202 notifications, 405 other methods. Optional bearer-protected return-status. No SSE, DELETE session or long-lived GET in current mcp.rs. Keep this narrower behavior.
- Preserve current limits separately. Native exchange caps replies at 8 MiB, runner tickets 4 KiB, OIDC 256 KiB and 8s, Connect client 12s, runner has a 300s request. Server disables default limit on protected routes, actions checks one serialized body at 8 MiB and join reads with usize::MAX. A universal 8 MiB wire limit changes behavior. Establish route caps with large payload fixtures before tightening.
- Client GET/POST JSON and form, HTTPS except permitted local HTTP, DNS/IDN and IP hosts, prefix preservation, 1xx then final, chunked, length and close-delimited replies, identity encoding, bounded decoded bytes and no blind retries. Connect and runner explicitly disable proxy and redirects. Provider disables redirects, validates issuer and JWKS separately. Preserve native edit/adjust/stop receipt retries after 200 and 1,000ms, never replay arbitrary POST. menu/update.rs:208 already uses system curl with HTTPS-only redirects and system proxy. plugin_files.rs:197 uses git clone and local unzip. Neither requires extending our client. Dockerfile currently installs neither tool, a separate deployment issue.
- WS /api/ws consumes a one-use ticket before upgrade error, subscribes to revocations before checking access. Validate version 13, key, 101 and accept, carry leftover bytes forward. Client masks, server never masks. Bound whole fragmented messages, validate UTF-8, lengths, RSV, opcodes and close codes, handle interleaved ping/pong/close, no extensions. Preserve binary reply “binary”, text echo, topic checks and huddle signals. Keep independent frame tests.

## 3. TLS and system costs

**Use the same HTTP and WS state machines on both platforms.** Two transport modules suffice, one each for macOS and Linux. Expose connect, partial read/write, close and cancel with explicit hostname and deadline. Keep policy, URL, authentication, buffering and protocol above them. One common libpq module handles both systems. Keep separate small platform implementations for signatures/hash and collation. Mac notifications stay behind existing cfg. No OS-specific runner loop.

|Choice|Judgment|
|---|---|
|Mac Network.framework|Preferred for both HTTPS and WSS. Use system trust, host endpoint, TLS and HTTP/1.1 only. Own connection on a serial queue, one outstanding receive, bounded sends, copied buffers and a cancel-safe completion bridge through existing block2. Observe readiness, final content, errors and late callbacks. Prove direct connection policy on macOS 14 with a configured proxy, custom test roots and partial close. No API requiring a later OS.|
|NSURLSession|Smallest for a Mac-only client. Existing Foundation NSURLSession, NSError, NSURLRequest and block2 features resolve with zero new versions. Data delegate must cap bytes during download, disable cookie/cache sharing, control redirects/proxies and cancel on drop. [WebSocket task](https://developer.apple.com/documentation/foundation/urlsessionwebsockettask) supplies messages and pong callbacks, obscures frame-level behavior. It duplicates the portable runner client and adds another retry policy. Skip here.|
|security-framework directly or bare SecureTransport|First can avoid tempfile with a stream wrapper. Both use the deprecated SecureTransport API, SDK header explicitly directs callers to Network.framework. Hand declarations leave callbacks, trust, WouldBlock and shutdown to us. No new use.|
|Linux OpenSSL|Use trixie libssl and libcrypto through narrow reviewed declarations or a C shim compiled by system cc. Use documented functions, a shim for macros. Default CA paths, peer verification, DNS SNI and [host or IP verification](https://docs.openssl.org/3.5/man3/SSL_set1_host/), check every result, SSL_get_error immediately on same thread, retry WANT_READ or WANT_WRITE in either direction with same data, drain pending plaintext, distinguish close_notify from truncation. No implementation of TLS primitives. Use the same interface for server discovery/JWKS and runner HTTPS/WSS. No inbound TLS in current server, proxy terminates it.|
|native-tls|Retain until parity. Small surface but Mac identity import alone needs temporary Keychain directories, dragging filesystem and random helpers into client builds. On Linux adds 10 normal and 5 build versions over the 19. If the direct TLS adapter fails validation prefer this fallback to weaker checks. openssl crate alone adds 7+5, openssl-sys 1+5.|
|System libcurl|Reasonable Linux GET-only fallback, but adds 13 packages and 11,707 KiB beyond libpq and still leaves live stream work. No general client just for OIDC.|
|PostgreSQL|Use libpq's own TLS negotiation and verification. Do not wrap PostgreSQL bytes in an HTTPS adapter. Runner main.rs:88–100 accepts explicit Unix socket or numeric loopback only, checks every host and hostaddr, rejects require. Validate expanded conninfo including service and env defaults, pin local TLS off and retain storage behavior. No runner need for remote TLS.|

Server database.rs:20–70 defaults to disable, maps allow/prefer/require to mandatory encryption without verification, verify-ca skips hostname, other verifying modes check both. A readable custom PEM replaces built-in roots, unreadable falls back, malformed fails. Client certificates ignored. Preserve 30s total connect limit. [libpq SSL](https://www.postgresql.org/docs/17/libpq-ssl.html) and [connection parameters](https://www.postgresql.org/docs/17/libpq-connect.html) differ. Disable GSS encryption where TLS is required, prevent ambient service, client cert and root file changes, test require with a stray root.crt, system roots demanding verify-full, and verify-ca with explicit CA bundle. No silent plaintext fallback. libpq OpenSSL system roots on Mac do not automatically reproduce Keychain trust, including user overrides. tools/postgres-mac/build.sh:25 builds 18.6 without SSL. Package and sign SSL-enabled libpq and its private libraries for Mac remote server or keep existing driver until trust and size proven. A Mac-only local runner can use the plain build. No measurements of a rebuilt Mac runtime.

### Counts

Locked cargo tree by version excluding workspace packages, explicit arm64 targets. Build column includes normal and build, all adds dev. Proposed counts use scratch manifests with actual retained features and io-util for HTTP, process on runner, httparse and zero Cargo edges for direct system calls. No binaries built. Linux set includes domain/storage, runner also notify, whose Linux implementation does nothing. The server currently has a Mac-only Connect dev edge. Test it independently as above.

|Target|Normal|With build|With dev and build|Proposed normal + build|
|---|---:|---:|---:|---:|
|Six Mac programs|261|265|265 across six roots, 266 with website|76 with Keychain wrapper, 72 without|
|Linux server|199|208|209|19|
|Linux runner|157|163|214|19|
|Linux union|205|214|214|19|

The 19 are Tokio and its 12 children including libc, five JSON crates and httparse. Removing io-util yields 18 for server alone but our I/O uses it. Linux build stage already installs libssl-dev and pkg-config. Add libpq-dev and libicu-dev for server linking, libpq-dev for runner, and corresponding runtime packages. Use both Mac and Linux implementations for SHA and signatures. Cross-check root ICU against the current Rust order for actual send recipients, combining marks, emoji and equal names. Linux ICU symbols are versioned, use system headers in shim. Keep the Rust collator if the two platforms choose different recipients.

Measured from [trixie arm64 Packages](https://deb.debian.org/debian/dists/trixie/main/binary-arm64/Packages.xz) and [slim base manifest](https://raw.githubusercontent.com/debuerreotype/docker-debian-artifacts/dist-arm64v8/trixie/slim/rootfs.manifest), Depends/Pre-Depends first alternatives, no recommends, Installed-Size in KiB. These are estimates, no image pulled. Base and mirror patch levels differ, including SSL 3.5.10 vs 3.5.9. Recheck at image pin.

|Library|Own KiB|Added over current Dockerfile|What comes along|
|---|---:|---|---|
|libssl3t64|8,025|0|Already in slim with libc6, libzstd1, zlib1g and openssl-provider-legacy (422). Dockerfile's ca-certificates already adds openssl CLI 2,567 + certificates 387. Build libssl-dev 16,446.|
|libpq5 17.12|1,131|10 packages, 4,275 KiB installed, 1,068,344 bytes archives|libcom-err2, libgssapi-krb5-2, libk5crypto3, libkeyutils1, libkrb5-3, libkrb5support0, libldap2, libsasl2-2, libsasl2-modules-db. Uses existing OpenSSL. libpq-dev itself 623. Avoid v18-only API.|
|libicu76 76.1|37,547|1 package, 37,547 KiB installed, 9,523,672 bytes archive|libc6, libgcc-s1 and libstdc++6 already present. libicu-dev itself 50,168 plus icu-devtools and libc headers at build only. No runner dependency.|

Total server increment 41,822 KiB before Rust binary shrink. Runner needs only 4,275 KiB over that same base with CA certificates, plus its actual local PostgreSQL server if not separately provisioned. libpq alone is a client. Dockerfile.deploy ships only the server.

## 4. Individual audit

Fixed-graph removal in deps.py gives 83 before httparse. Resolving again from retained manifests gives 83 **including** httparse because rand_core drops out when getrandom loses features. Removing native-tls then saves seven, removing Security wrappers another four. Removing Tokio now saves twelve as errno is no longer shared. Removing macros saves five but breaks select!, join!, runtime and 133 test attributes. No separate Tokio tree for tests. No Mac test-only external version beyond the six-root normal/build union. Linux adds futures-macro in server tests, runner tests import the whole server. Test TLS fixtures still use native-tls in startup, shared_https, worker, native transport and live. Replace with independent loopback peers using existing dated test certificates before claiming removal across dev. Test certificate scripts use openssl CLI. No new Cargo build helper assumed.

Table base is the 83 with httparse and native-tls. Below counts distinct descendants. Alone counts versions lost **including self** if all incoming edges to that package vanish, a graph statistic, not permission to remove a required child. Direct children give the complete graph by following rows. Lines count nonblank non-// Rust source under src and build.rs including inline tests, generated bindings and other targets. These are source exposure, not linked size. Rune has large test and feature trees. Shared closures cannot be added. Reference totals including children are Rune 2,932,397, Tokio 242,428, WebKit 340,890, native-tls 196,212, security-framework 138,951, serde_json 31,130 and pulldown 28,228.

Use is direct workspace **distinct function-like/type-like names, files**. Lexical scan of qualified paths and expanded imports in applications and crates, matched to fn and type declarations in sources. A dash means no direct paths, including transitive and proposed packages. Estimates miss inferred methods, aliases, macros and reexports and can count homonyms or cfg-disabled code. No compiler analysis. In particular WebKit delegates and editor iterator methods are reached through types. Rune paths are via the facade, so zero direct imports of an internal package do not indicate dead code. For scale there are 928 Tokio paths, 661 serde_json, 536 Rune and 334 libc, including tests. Source observations take precedence over symbol guesses.


### Resolved Mac model

|Package|Use F/T, files|Lines|Below|Alone|Direct children|Job, alternative and verdict|
|---|---|---:|---:|---:|---|---|
|tokio 1.55.0|21/25, 103 + macros|53,464|12|11|bytes, libc, mio, pin-project-lite, signal-hook-registry, socket2, tokio-macros|Keep. Scheduling, signals, timers, locks, channels, TCP and pipes. See §1 for thread cost.|
|mio 1.2.6|—|8,335|1|1|libc|Keep through Tokio. epoll/kqueue readiness. Own reactor repeats platform work.|
|socket2 0.6.7|—|5,818|1|1|libc|Keep through Tokio. Socket options and setup beyond std. libc would duplicate it.|
|bytes 1.12.2|—|4,153|0|1|—|Keep through io-util. Shared buffers. Vec works in our codec only.|
|pin-project-lite 0.2.19|—|1,378|0|1|—|Keep. Safe pinned future projections. Hand projection requires unsafe invariants.|
|signal-hook-registry 1.4.9|—|685|2|1|errno, libc|Keep. Shares Unix signal callbacks. Self-pipe handling complicates shutdown.|
|errno 0.3.15|—|325|1|1|libc|Keep. OS failure codes in signal machinery. std last_os_error cannot remove this edge.|
|tokio-macros 2.7.2|—|801|4|5|proc-macro2, quote, syn|Keep. Test/main and select helpers. Manual block_on alone cannot remove.|
|syn 3.0.10|—|43,318|3|1|proc-macro2, quote, unicode-ident|Keep via macros. Rust syntax parsing. Token splits cannot parse general signatures.|
|quote 1.0.47|—|1,547|2|1|proc-macro2|Keep via macros. Token generation. Manual TokenStream is upstream work.|
|proc-macro2 1.0.107|—|4,669|1|1|unicode-ident|Keep via macros. Tokens and spans. Compiler-only API would require upstream change.|
|unicode-ident 1.0.27|—|703|0|1|—|Keep via macros. Unicode identifiers. ASCII subset breaks Rust syntax.|
|serde_json 1.0.157|10/5, 242|12,839|4|4|itoa, memchr, serde_core, zmij|Keep. Dynamic Value, json!, arbitrary precision, receipts, duplicate-sensitive readers. Foundation changes number semantics and fails Linux.|
|serde_core 1.0.230|—|7,242|0|1|—|Keep. Value visitor and serialization traits. No need for full serde derive.|
|itoa 1.0.19|—|323|0|1|—|Keep. Integer formatting. std formatting viable upstream only.|
|zmij 1.0.23|—|1,652|0|1|—|Keep. Exact float output. std can change serialized bytes.|
|memchr 2.8.4|—|9,074|0|1|—|Keep. JSON and Markdown byte scanning. Iterator loop saves nothing independently.|
|pulldown-cmark 0.13.6|1/10, 2 + methods|11,770|3|2|bitflags, memchr, unicase|Keep. Editor offsets, nested delimiters, tables and strike. Site needs YAML, footnotes, smart punctuation and HTML. See comparison below.|
|unicase 2.10.0|—|2,666|0|1|—|Keep. Case-insensitive Markdown labels. Simple lowercase loses Unicode equivalence.|
|bitflags 2.13.2|—|4,718|0|1|—|Keep. Markdown options, framework masks and Security. Plain integers change generated APIs.|
|libc 0.2.192|28/13, 27|117,232|0|1|—|Keep. waitid, process groups, locks, kevent, pipes, peer identity, random and shared memory. Hand ABI across two targets too brittle.|
|native-tls 0.2.18|4/5, 8|2,391|13|7|libc, security-framework, security-framework-sys, tempfile|Remove after §3. Identity, CA, stream and acceptor. tempfile is for Mac identity import.|
|tempfile 3.27.0|—|1,289|8|6|fastrand, getrandom, once_cell, rustix|Drop with TLS. Temporary Keychain ownership. No direct user, existing scratch helpers suffice elsewhere.|
|fastrand 2.5.0|—|615|0|1|—|Drop with tempfile. Temporary names. System random already used.|
|getrandom 0.4.4|—|1,749|2|2|cfg-if, libc|Drop with tempfile. OS entropy. Existing domain random for our own needs.|
|cfg-if 1.0.5|—|143|0|1|—|Drop with TLS. Platform branches. Use cfg attributes.|
|once_cell 1.21.4|—|1,131|0|1|—|Drop with tempfile. Lazy init. std OnceLock suffices.|
|rustix 1.1.7|—|49,618|3|1|bitflags, errno, libc|Drop with tempfile. File descriptors and filesystem flags. std and existing libc.|
|security-framework 3.7.0|3/0, 4|7,703|5|2|bitflags, core-foundation, core-foundation-sys, libc, security-framework-sys|Drop after TLS. Three generic password calls. Use system SecItemAdd, Update on duplicate, CopyMatching and Delete via existing typed CF/ObjC. Preserve service, account, missing-item error and releases.|
|security-framework-sys 2.17.0|—|1,854|2|1|core-foundation-sys, libc|Drop with wrappers if signing also uses direct Security declarations. Recount if retained.|
|core-foundation 0.10.1|—|2,850|2|1|core-foundation-sys, libc|Drop old wrapper. CF objects overlap objc2-core-foundation. Audit retained versus borrowed results.|
|core-foundation-sys 0.8.7|—|4,594|0|1|—|Drop with old CF. Existing objc2 CF types cover data and dictionaries.|
|objc2 0.6.5|1/12, 14 + macros|15,440|1|2|objc2-encode|Keep. Retained and weak refs, selectors, class and delegate registration, main-thread checks. Rune objc is a separate internal ABI with no drop-in typed delegates.|
|objc2-encode 4.1.0|—|1,856|0|1|—|Keep. Method type encodings. Hand strings risk ABI mismatch.|
|block2 0.6.2|1/2, 2|1,562|2|1|objc2|Keep. RcBlock for spelling and notices, WebKit callbacks and proposed networking. Raw block copying and lifetimes are hard.|
|objc2-core-foundation 0.3.2|—|31,343|3|1|bitflags, objc2|Keep. Typed CF geometry and values. Hand layouts duplicate generated types.|
|objc2-foundation 0.3.2|1/20, 16|56,329|4|1|bitflags, objc2, objc2-core-foundation|Keep. Strings, arrays, dates, timezone, requests, run loops and data. Trim features only with caller checks.|
|objc2-app-kit 0.3.2|2/21, 12|84,506|7|1|bitflags, block2, libc, objc2, objc2-core-foundation, objc2-foundation|Keep. Status item, menus, responders, events, spell checking and native views. Rewriting in ObjC moves the same ownership burden.|
|objc2-web-kit 0.3.2|0/28, 9|27,904|8|1|bitflags, objc2, objc2-app-kit, objc2-core-foundation, objc2-foundation|Keep. Audio and viewer delegates, content isolation, permissions and snapshots. Raw messages lose protocol checks.|
|raw-window-handle 0.6.2|0/4, 6|752|0|1|—|Keep. AppKit view exchange with Rune. Reexport would save no version.|
|bytemuck 1.25.2|—|2,122|0|1|—|Keep through Rune. GPU layout casts. Hand pointer casts add unsafe code.|
|procwatch 0.1.0|—|5,279|1|1|libc|Keep through Rune. Memory and allocation gauges. Mach statistics possible upstream. Same Git revision despite separate name.|
|rune 0.0.1|~25/116, 115|968,011|43|40|bytemuck, libc, procwatch, raw-window-handle, rune-a11y, rune-codecs, rune-core, rune-devtools, rune-edit, rune-el, rune-gpu, rune-host, rune-image, rune-layout, rune-motion, rune-objc, rune-paint, rune-present, rune-render-core, rune-render-fx, rune-runtime, rune-runtime-a11y, rune-runtime-paint, rune-shape, rune-shell, rune-staging, rune-text, rune-transfer, rune-vector, rune-window|Keep. Core window and UI kit. AppKit rewrite would replace input, layout, accessibility, editing and painting together.|
|rune-a11y 0.0.1|—|51,725|5|1|rune-core, rune-objc|Keep. Accessibility tree and Mac bridge. NSAccessibility alone lacks app tree mapping.|
|rune-alloc 0.1.0|—|3,711|0|1|—|Keep. Shared containers, hash and byte utilities. std requires upstream conversion.|
|rune-avif-parse 0.1.0|—|1,990|0|1|—|Keep. AVIF box checks and limits before ImageIO. OS decode alone misses validation.|
|rune-brotli 0.1.0|—|1,793|0|1|—|Keep. WOFF2 decompression. Switch to uncompressed bundled fonts only after size and glyph checks.|
|rune-codecs 0.1.0|1/1, 1|5,998|1|1|rune-deflate|Keep. PNG/APNG and GIF. Direct read_info checks finite zero repeat. ImageIO loop metadata needs parity.|
|rune-core 0.0.1|—|40,360|3|1|libc, rune-alloc, rune-motion|Keep. Theme, state, clocks, tracked reads and task primitives. std lacks UI state semantics.|
|rune-deflate 0.1.0|—|4,851|0|1|—|Keep. PNG and compressed vectors. System zlib requires upstream codec changes.|
|rune-devtools 0.0.1|—|54,486|41|1|bytemuck, libc, procwatch, rune-codecs, rune-core, rune-el, rune-gpu, rune-host, rune-image, rune-motion, rune-runtime, rune-runtime-a11y, rune-runtime-paint, rune-staging, rune-transfer, rune-window|Challenge upstream. full-runtime forces dependency, png forwarded. No direct tooling need. Gate diagnostics upstream after runtime imports split.|
|rune-edit 0.0.1|—|28,858|7|1|rune-core, rune-text-types|Keep. IME, selection and undo. NSTextView would change editing behavior.|
|rune-el 0.0.1|—|97,053|25|1|procwatch, rune-a11y, rune-core, rune-edit, rune-image, rune-layout, rune-motion, rune-paint, rune-present, rune-shape, rune-text-types, rune-transfer, rune-vector|Keep. Elements and event/layout builders. AppKit views require redesign.|
|rune-font 0.1.0|—|43,120|2|1|rune-alloc, rune-unicode|Keep. Font tables, shaping and AAT. CoreText possible upstream with metric parity.|
|rune-gpu 0.0.1|—|116,545|8|1|bytemuck, libc, procwatch, raw-window-handle, rune-alloc, rune-core, rune-objc|Keep. Metal resources and shader backends. Direct Metal duplicates renderer.|
|rune-host 0.0.1|—|220,920|38|1|bytemuck, libc, procwatch, raw-window-handle, rune-a11y, rune-codecs, rune-core, rune-el, rune-gpu, rune-image, rune-motion, rune-objc, rune-paint, rune-present, rune-render-core, rune-render-fx, rune-runtime, rune-staging, rune-text, rune-transfer, rune-window|Keep. Native lifecycle, input, presentation and menus. NSApplication alone insufficient.|
|rune-image 0.0.1|—|89,769|16|4|libc, procwatch, rune-avif-parse, rune-codecs, rune-core, rune-deflate, rune-jpeg, rune-objc, rune-svg, rune-vector, rune-webp|Keep. Decode, color and texture atlas. ImageIO supplies only part.|
|rune-jpeg 0.1.0|—|3,857|0|1|—|Keep for JPEG. ImageIO feasible upstream with progressive and color fixtures.|
|rune-justify 0.1.0|—|1,658|0|1|—|Challenge upstream. Whole-paragraph line solver. No direct demand demonstrated. Gate only if text defaults unaffected.|
|rune-layout 0.0.1|—|27,986|0|1|—|Keep. Retained layout and grid. Auto Layout differs.|
|rune-motion 0.1.0|—|28,534|1|1|rune-alloc|Keep. Animation clocks, curves and springs. Core Animation does not drive Rune state.|
|rune-objc 0.1.0|—|19,276|0|1|—|Keep via Rune. Internal Objective-C, Metal and CoreText bindings. Sharing objc2 needs upstream conversion.|
|rune-paint 0.0.1|—|7,759|5|1|bytemuck, rune-core, rune-motion|Keep. Packed paint records shared with shaders. Hand replacement changes ABI.|
|rune-present 0.0.1|—|38,062|7|1|bytemuck, procwatch, rune-core, rune-motion, rune-paint|Keep. Frame and retained-layer presentation. CAMetalLayer alone lacks layer bookkeeping.|
|rune-render-core 0.0.1|—|95,749|23|1|bytemuck, libc, procwatch, rune-core, rune-gpu, rune-image, rune-objc, rune-paint, rune-present, rune-staging|Keep. Batching and compositing. Direct Metal requires new pipelines.|
|rune-render-fx 0.0.1|—|45,040|24|1|bytemuck, procwatch, rune-alloc, rune-core, rune-gpu, rune-image, rune-motion, rune-objc, rune-paint, rune-present, rune-render-core, rune-staging|Keep. Blur and effect passes. Native material views differ in clipping and ordering.|
|rune-runtime 0.0.1|—|210,274|35|1|bytemuck, procwatch, rune-a11y, rune-core, rune-edit, rune-el, rune-image, rune-layout, rune-motion, rune-paint, rune-present, rune-render-core, rune-text, rune-transfer|Keep. Focus, dispatch, tree updates and scheduling. No std substitute.|
|rune-runtime-a11y 0.0.1|—|33,451|36|1|procwatch, rune-a11y, rune-core, rune-el, rune-layout, rune-motion, rune-runtime, rune-text|Keep. Runtime to accessibility mapping. AppKit alone lacks element state.|
|rune-runtime-paint 0.0.1|—|84,851|36|1|bytemuck, procwatch, rune-core, rune-edit, rune-el, rune-image, rune-layout, rune-motion, rune-paint, rune-present, rune-render-core, rune-runtime, rune-text|Keep. Turns element state into paint operations. Removing needs alternate renderer.|
|rune-shape 0.0.1|—|14,124|4|1|rune-core|Keep. Strokes, fills and polygon paths. CoreGraphics requires new renderer path.|
|rune-shell 0.0.1|—|79,788|39|1|libc, raw-window-handle, rune-core, rune-el, rune-gpu, rune-host, rune-image, rune-motion, rune-objc, rune-staging, rune-transfer, rune-window|Keep. Window orchestration and desktop dialogs. Direct AppKit duplicates host lifecycle.|
|rune-staging 0.0.1|—|5,691|9|1|rune-core, rune-gpu|Keep. Reused GPU upload buffers. Per-write allocation is a regression risk.|
|rune-svg 0.0.1|—|26,712|7|1|rune-core, rune-deflate, rune-font|Keep. SVG parsing including text and images. WebKit rendering changes isolation and raster behavior.|
|rune-text 0.0.1|—|181,443|24|5|libc, procwatch, rune-core, rune-font, rune-image, rune-justify, rune-motion, rune-objc, rune-paint, rune-shape, rune-svg, rune-text-fonts, rune-text-raster, rune-text-types, rune-unicode|Keep. Shaping, line layout, metrics and navigation. CoreText alone changes hit testing.|
|rune-text-fonts 0.0.1|—|30,173|10|2|libc, procwatch, rune-brotli, rune-core, rune-font, rune-objc, rune-text-types, rune-unicode|Keep. Font selection, registration and WOFF2. OS fonts alter layout.|
|rune-text-raster 0.0.1|—|28,163|22|1|bytemuck, libc, procwatch, rune-core, rune-font, rune-image, rune-motion, rune-objc, rune-paint, rune-shape, rune-svg, rune-text-fonts, rune-text-types|Keep. Glyph and icon atlas. CoreGraphics alone lacks cache integration.|
|rune-text-types 0.0.1|—|10,044|6|1|rune-core, rune-motion, rune-objc, rune-unicode|Keep. Shared glyph and text geometry contracts. Private types cannot interoperate.|
|rune-transfer 0.0.1|—|27,714|17|1|libc, rune-codecs, rune-core, rune-image, rune-objc|Keep. Clipboard and drag payloads. NSPasteboard alone loses host coordination.|
|rune-unicode 0.1.0|—|4,621|0|1|—|Keep. Text properties. System ICU would require upstream changes and version checks.|
|rune-vector 0.0.1|—|11,334|6|1|rune-core, rune-deflate, rune-motion, rune-shape|Challenge upstream. Retained animated vector scenes bundled with shell. Prove icons and motion independent first.|
|rune-webp 0.1.0|—|4,862|0|1|—|Keep. Animated and still WebP. ImageIO substitute needs animation and alpha parity.|
|rune-window 0.0.1|—|56,656|6|1|raw-window-handle, rune-alloc, rune-core, rune-objc|Keep. Keyboard, cursor, native handles and lifecycle. AppKit mapping is already integrated.|
|httparse 1.10.1|—|3,097|0|1|—|Add. Heads and chunk sizes. Own framing as in §2.|

### Build, website, alternative and Linux-only additions

|Package|Use F/T, files|Lines|Below|Alone|Direct children|Job, alternative and verdict|
|---|---|---:|---:|---:|---|---|
|autocfg 1.5.2|—|532|0|—|—|Drop with num-traits. Build capability probing. Fixed toolchain otherwise.|
|rustc_version 0.4.1|—|274|1|—|semver|Drop with curve25519-dalek. Build compiler version lookup.|
|semver 1.0.28|—|1,313|0|—|—|Drop with rustc_version. Version parsing. No app need.|
|version_check 0.9.5|—|577|0|—|—|Drop with generic-array. Build rustc feature probes.|
|pulldown-cmark-escape 0.11.0|—|316|0|—|—|Keep website only. HTML escaping through pulldown html. Avoid own escaping.|
|rune-markdown 0.1.0|—|7,559|0|—|—|Skip. Zero children and offsets but incomplete website contract.|
|rand_core 0.10.1|—|403|0|—|—|Drops on re-resolution. RNG traits via unified getrandom features. No app need.|
|cc 1.15.0|—|9,188|2|—|find-msvc-tools, shlex|Drop with openssl-sys. Native compiler invocation. System cc for tiny shim.|
|find-msvc-tools 0.1.18|—|2,328|0|—|—|Drop with cc. Compiler discovery even on Linux host graph.|
|pkg-config 0.3.34|—|866|0|—|—|Drop Rust helper with openssl-sys. System pkg-config already available in builder.|
|shlex 2.0.1|—|528|0|—|—|Drop with cc. Compiler flag splitting. Pass argument vectors.|
|vcpkg 0.2.15|—|1,383|0|—|—|Drop with openssl-sys. Windows library discovery present in build graph.|
|futures-macro 0.3.34|—|539|4|—|proc-macro2, quote, syn|Drop with futures-util. Server test async macros. Tokio already present.|
|openssl 0.10.83|—|27,431|16|—|bitflags, cfg-if, foreign-types, libc, openssl-macros, openssl-sys|Skip Rust wrapper if system adapter passes. Otherwise preferred Linux-only safe fallback.|
|openssl-sys 0.9.119|—|9,319|6|—|cc, libc, pkg-config, vcpkg|Skip broad declarations and build discovery if narrow shim passes.|
|openssl-macros 0.1.2|—|27|4|—|proc-macro2, quote, syn|Drop with openssl. Generates bindings support.|
|openssl-probe 0.2.2|—|150|0|—|—|Drop with native-tls. Root location discovery via OpenSSL default paths.|
|foreign-types 0.3.2|—|93|1|—|foreign-types-shared|Drop with openssl. Opaque object ownership. Narrow RAII wrappers.|
|foreign-types-shared 0.1.1|—|26|0|—|—|Drop with foreign-types. Shared pointer traits.|
|log 0.4.35|—|3,490|0|—|—|Drop Linux TLS logging facade. Use existing domain logging.|

### Rune switches and smaller alternatives

Rune 307a983, defaults off. 40 rune-prefixed packages including the facade. Its four other names are bytemuck, libc, procwatch and raw-window-handle. Direct rune-codecs adds zero because Rune already needs it. Removing only the facade leaves codecs and deflate via that direct edge, which explains the marginal 40 including the facade and two exclusive outside names. 22 explicit switches checked against applications/native/Cargo.toml, upstream manifests and plans/rust-parity/rune-options.md. A feature can matter without adding a package.

|Feature|Verdict and proof to keep|
|---|---|
|accessibility|Keep screen reader tree, actions and keyboard navigation.|
|metal-backend|Keep. Only selected Mac GPU path.|
|png|Keep pasted and review PNGs. Removing this flag in isolation saved zero versions.|
|jpeg|Keep photographic reviews including progressive JPEG.|
|gif|Keep animation and repeat count.|
|webp|Keep animated and still review files.|
|bmp|Keep existing review fixture. No separate codec crate.|
|svg|Keep icons and review vectors.|
|text-edit|Keep IME, selection, undo and typing.|
|uber-shaders|Remove explicit flag. layer-effects and desktop-shell each enable it. Zero packages saved.|
|macos-standard-menus|Keep Edit and Window commands.|
|woff2|Keep embedded Space fonts. Compare uncompressed font assets before dropping Brotli.|
|layer-effects|Keep backdrop blur and retained layers.|
|virtual-list|Keep long lists and offscreen keyboard focus.|
|native-file-dialog|Keep Add a folder and NSOpenPanel in packaged app.|
|aat|Keep joined family emoji, flags and skin tones.|
|animated|Keep GIF, APNG and WebP playback.|
|icc|Keep Display P3 screenshot colors.|
|ico|Keep review previews.|
|avif|Keep AVIF preview. Adds rune-avif-parse even with Mac ImageIO.|
|svg-raster|Keep embedded bitmap layers.|
|svg-text|Keep chart labels. Existing four font fallback still misses scripts.|

Both menu and picker force desktop-shell and thus app-drag, animated-icons, css-grid, terminal-grid and memory-inspect. Picker forwards dbus, with no Mac DBus package. Full-runtime forces rune-devtools even with devtools off. text-full, text-selection, a11y-tree and icons are implied. Ask upstream to isolate unused shell and diagnostics paths before considering a fork. Check screenshots, memory, keyboard focus and non-Latin text. A Cargo edge alone does not show linked machine code.

**Markdown challenger.** At this same revision rune-markdown offers Parser::new_ext and into_offset_iter, 7,559 lines and no dependencies. Scratch tree swaps pulldown and unicase for one package, 76 to 75. But the site uses MetadataBlockKind::YamlStyle and html::push_html, absent from Rune's public surface. Keeping both would duplicate parsers. Reconsider only with offset parity on nesting, whitespace breaks, references and tables plus identical rendered site HTML. Foundation attributed Markdown cannot supply the source contract.

**Validation boundary.** Counts were checked with cargo tree and offline scratch manifests. No application tests, benchmarks, builds or repo edits. F/T measurements are name-based estimates, including manual exclusions for module and macro collisions. Neither production memory, Mac signing and trust, nor output parity has been proved.
