# Outside packages: the joint decision (2026-12-29)

**Choices are made for Macs with Apple silicon, and for the company server and the agent runner on Linux too** (owner, 2026-12-29). On Linux that is `crates/server` and `crates/runner` with `crates/storage`, `crates/domain` and `crates/notify`, and the image's own libraries count as the system's there.

The owner on the plan (2026-12-29): "10k lines is not bad, the relevant part is what does it take to optimize and make that code robust. Be smart about where you pull in a library as a core piece or not. Stuff that is core to rust and the runtime like std & Tokio is more acceptable than bloated libraries and drivers where we use tiny pieces, or just tiny scripts." So a replacement for a big piece takes over only after it has proven itself:

- **HTTP and live connections:** every split of the input, random broken input, slow and vanishing clients, 1,500 idle connections, a proxy in front, and speed no worse than axum. If it does not hold, `hyper` takes its place.
- **Database:** the trial's numbers, a lost network, cancelled callers, rollback. If it does not hold, today's driver stays.
- **Encryption:** `native-tls` stays unless the direct way is as safe and clearly simpler. Few packages saved are no reason.

The rule is in CLAUDE.md, "Dependencies". Two reviews (lead and Codex) went through every direct package with its whole tree. Counts are package versions in the six shipped Mac programs, from `cargo tree`; line counts are estimates. Nothing below is proven until its package is built and compared with the old behaviour.

Start 296 (254 not Rune). After the first round 261 (220 not Rune), after name sorting and login tokens 214 (173 not Rune). With all of the big jobs below 83, or 85 with `ring`.

## First round, done

Our own code or the system's now does what these did: `uuid`, `semver`, `subtle`, `sha1`, `percent-encoding`, `base64`, `getrandom`, `socket2`, `rustix`, `tokio-util`, `serde` with its derive, `rune-json`, `rune-notify`, `objc2-service-management`, `rmcp`, `tempfile`, `time`; in tests `rcgen` and `rustls`. Some stay in the tree because a package below still brings them.

## Left, for the joint session with the owner

"Left after" adds up from row to row.

| Job | Packages of ours | Left after |
|---|---|---:|
| Web server and client | `axum`, `reqwest`, `ureq`, `rune-http` | 225 |
| Live connections | `tungstenite`, `tokio-tungstenite`, `futures-util` | 213 |
| Login tokens and SHA-256 | `jsonwebtoken`, `sha2` | 161 |
| Name sorting | `icu_collator` | 132 |
| Database client | `postgres`, `tokio-postgres`, `postgres-native-tls` | 83 |

The last 83: Rune 40, Tokio and what it needs, the Mac bindings (`objc2` and its family), `serde_json`, `pulldown-cmark`, `native-tls`, `security-framework`, `libc`.

## Security work: small verified packages, not our own code

The owner's decision, and it overrules the Codex review below where they differ. It covers encryption, signature checks and the Keychain. Random ids and small helpers are not security work.

- **Stay:** `native-tls` (the system's own encryption; step 17 of the review is dropped) and `security-framework` (Keychain; `native-tls` brings it anyway; step 7 is dropped).
- **`jsonwebtoken` goes**, it saves 41 packages once the other web changes are in. The rules for a login token stay in `join.rs`; the signature itself is checked by the system's library, or by one verified package if that cannot do every kind (next section).
- **`sha2` goes with it:** whatever checks the signatures also does SHA-256 and SHA-512, and without `sha2` 11 packages fewer remain.
- Done: RS, PS, ES 256 and 384, checked by Security.framework and libcrypto. **EdDSA is no longer accepted** (macOS has no C function for it); the owner was told. Name sorting is done too, by the system's ICU.

## Picks for the big jobs

The owner's measure: a light library with few packages, chosen because it is proven in heavy use or efficient. Its lines count as our code and every package is a risk. "Adds" is packages on top of the 82 that remain on the Mac; lines are code lines of what is added, without comments and tests, all systems' files included.

| Job | Candidate | Adds | Lines | |
|---|---|---:|---:|---|
| Web server and client | today's `axum` alone | 48 | 177,000 | goes |
| | `hyper`, server and client | 10 | 33,000 | fallback, if our own layer does not hold up |
| | `tiny_http` | 5 | 11,000 | blocking, server only, no fit for `tokio` |
| | **`httparse`** and our own layer on `tokio` | **1** | **3,100** | first choice: it is the parser inside `hyper`, the part that reads hostile input |
| Live connections | `tungstenite` | 18 | 71,000 | goes; `fastwebsockets` adds 9 |
| | **our own frames** on the same layer | **0** | | first choice; a short, fixed standard |
| Signatures and SHA-256 | **the system's library** through what `native-tls` already brings (Security on the Mac, OpenSSL on Linux) | **0** | | first choice, if both check every signature kind we accept today, EdDSA too |
| | `ring` | 2 | 184,000 | fallback; last release March 2025 |
| | `aws-lc-rs` | 3 | 1,757,000 | too big |
| Database | **`libpq`**, its few functions declared by us | **0** | | first choice, below |

With the first choices about 83 packages remain, with `ring` about 85.

## Database client: scouted before writing one

What we use: parameterised queries, batches, prepared statements, transactions with isolation levels, SQL error codes; both blocking and async callers. No LISTEN. Only the server can use TLS to the database: `DATABASE_URL` decides, and without a word there it is off (`crates/server/src/database.rs`). The runner and storage connect without it.

"Adds" is what the client brings on top of the 82 that remain.

| Client | Adds | Verdict |
|---|---:|---|
| today's `postgres`, `tokio-postgres`, `postgres-native-tls` | 50 | what we replace |
| libpq, PostgreSQL's own C client, with our own thin layer | 0 (1 with `pq-sys`, 5 with the `libpq` crate) | **first choice**: maintained by PostgreSQL, already inside our Mac app |
| `wtx` with `postgres` and `crypto-alr` | 5 | runner-up: async only as we would use it, 92,000 lines of which we would use a small part, brings AWS's crypto library, MPL licence, few users |
| `pg_stream` | 13 | protocol pieces, not a client |
| `bsql-driver-postgres` | 20 | almost unused, last release April 2026 |
| `pg-wired` | 21 | almost unused, last release May 2026 |
| `postgres_sync` | 26 | no TLS, last release September 2025 |
| `xitca-postgres` | 32 | too many packages |
| `zero-postgres`, `pg-proto`, `sqlx-postgres` | not counted, trees of 81 to 102 | too many packages |

`diesel` is a query builder and its own tree is 18; it uses libpq too, so it adds nothing we want.

To settle before the drivers go, in a small trial:
- the libpq in the Mac app is built without TLS: does a Mac server ever reach a remote database, and what does building it with TLS cost in size;
- speed and number of connections against today's driver, waiting without blocking a Tokio thread, transactions rolled back when dropped, the TLS modes of `database.rs`.

If the trial fails, today's drivers stay until a better answer exists.

---

## Which Rust packages earn their place?

At 246ab3dfb I get **296 versions today, 132 after replacing the web stack, 70 if database and OS work also passes**. Of the last 70, 39 belong to Rune. Treat 70 as a target with conditions. No replacement has been built or timed here.

I ran deps.py on the six Mac roots and followed every normal edge, counting distinct (name, version) pairs. Tree below excludes the named version itself, includes shared children, and uses the features of the combined build. The last column names the other users that keep important parts alive. Estimates include focused tests and caller edits. Shared code is charged once in the step table.

## Direct packages

|Package|Tree below|Actual job and what its tree supplies|Smallest substitute, estimated lines and hard part|Verdict|Goes with|
|---|---:|---|---|---|---|
|axum|95|Server routes, state, path/query/body extraction, middleware, errors, WS upgrade, runner bridge, Connect and test listeners. Hyper handles HTTP, Tower services, Serde forms, Tungstenite upgrades.|Tokio HTTP/1 reader/writer, method and path table, explicit body limits and error mapping, 2,000–3,000. Preserve framing, streaming, disconnects and auth order.|OUT, HARD|reqwest, both WS clients|
|block2|2|RcBlock for spell answers and WebKit completions. objc2 and encoding describe the callback ABI.|Objective-C callback bridge 250–500. Copy, release and thread lifetime cross Rust boundaries.|STAYS, hard lifetime rules|AppKit also requires it|
|futures-util|13|SinkExt and StreamExt send, next and flush in live worker and tests. Traits, channels, task helpers and macros come together.|Direct async read/write methods, 40–100. Keep partial reads across cancellation.|OUT NOW with WS|Axum, PostgreSQL, both WS packages|
|icu_collator|33|Default comparison in sidebar_lists, actions, mentions, plugins and send_target. Locale, normalization, properties, packed Unicode tables and their macros.|Root ICU comparison through system C calls, 300–600 with comparison corpus. Linux image must supply ICU. Versions can disagree on the winning recipient.|OUT, HARD only on matching order|reqwest URL/IDNA|
|jsonwebtoken|64|join.rs reads headers, filters JWKs, checks signatures and claims for joining and logout. RSA, EC, Ed25519, big integers, key formats, random and hashes.|Keep policy in join.rs. Parse JWS/JWK, call Security/CryptoKit and OpenSSL EVP, 1,300–2,200. Match key type, algorithm, padding, signature encoding, clock skew and claim types.|OUT, HARD|sha2, PG, WS for shared hash machinery|
|libc|0|Process inspection, signals, pipes, waitid, file locks, peer identity, kqueue, shared memory and OS structs.|C wrappers 700–1,200. Wrong layouts or constants silently break process ownership.|STAYS, hard ABI correctness|Rune, Tokio|
|native-tls|14|System trust and TLS streams for Mac HTTP/WS, database roots and modes, test identities and acceptors. Mac Security, Core Foundation and temporary file stack. Linux uses OpenSSL.|Small platform stream interface over Apple TLS and OpenSSL, 1,500–2,500. Nonblocking retries, SNI, custom roots, EOF and test server identities.|OUT, HARD last transport step|PG TLS, HTTP and WS, security-framework, tempfile|
|objc2|1|Retained objects, classes, delegates, selectors, main-thread checks. objc2-encode for method types.|Move delegates and ownership to Objective-C, 1,000–1,800 before framework calls. Callback lifetime and exceptions.|STAYS, hard ABI correctness|All framework packages and block2|
|objc2-foundation|4|Strings, arrays, data, dates, timezone, geometry, requests, errors and run loops. Core Foundation and flags.|Typed Objective-C bridge 600–1,000. Object ownership across asynchronous calls.|STAYS, core shared API|AppKit, WebKit, login|
|objc2-app-kit|7|Status item, menus, windows, views, spell checks and events. Foundation, blocks and OS types.|Objective-C menu, spelling and view hosts 900–1,600. First responder and thread rules.|STAYS, core UI|WebKit, spell, menu, audio|
|objc2-web-kit|8|Viewer and audio web views, navigation policy, isolated scripts, messages, content rules and snapshots. AppKit stack.|Objective-C delegates and view bridge 1,200–2,200. Navigation and teardown races.|STAYS, core embedded browser|AppKit, Foundation|
|objc2-service-management|5|Login agent status, register, unregister, open settings. Only Foundation stack underneath.|Four typed calls via existing objc2 plus service lookup, 80–150. Preserve approval state and NSError.|OUT NOW|Only top package goes|
|postgres|68|Blocking storage, migrations, backup support, runner, server and parity queries. Wraps async driver with runtime and iterators.|Blocking facade over same connection worker, 250–450. Preserve transaction scope and borrowed rows.|OUT, HARD as group|Both other PG packages|
|postgres-native-tls|78|MakeTlsConnector for server database. Tokio stream adaptation joins driver and native TLS.|Map database.rs modes and roots into replacement, 200–400. Verification semantics differ.|OUT, HARD|Both drivers, native-tls|
|tokio-postgres|67|Connections, parameterized queries, batches, rows, transactions, isolation and SQL errors. Protocol, types, SCRAM, normalization, hashing, sockets, locks, futures.|Prefer libpq connection owner, parameter and row adapters, 1,900–3,000. Preserve concurrency, rollback, SQLSTATE and nulls. See below.|OUT, HARD|postgres and TLS adapter|
|pulldown-cmark|3|Editor events and offsets, tables, strike. Website also renders task lists, smart punctuation, footnotes and metadata. Flags, byte search and case folding.|CommonMark parser and HTML writer 4,000–8,000. Nested delimiters, references and exact source spans affect edits.|STAYS, core parser and hard correctness|Website adds HTML escape helper separately|
|raw-window-handle|0|WindowHandle and AppKit view pointer exchanged with Rune viewer.|Use Rune re-export where already linked, 10–30. A private pointer type cannot satisfy Rune's interface.|STAYS, core interchange type|Rune requires same type|
|rcgen|15 test, 19 with build|Self-signed loopback, CA, SAN, dated leaves and keys. Ring, ASN.1, PEM, time, random, C build tools.|Test-only certificate generator using system openssl or dated fixtures, 200–400. Keep expired and wrong-host cases deterministic.|OUT NOW|rustls, time|
|reqwest|101|Runner health and token chunks, provider discovery/JWKS, Connect forms and bearer calls, parity, URL parsing including DATABASE_URL. Hyper/Tower, TLS, URL/IDNA, forms and JSON.|Shared HTTP client plus URL and form handling, 800–1,400 incremental. Preserve redirects policy, canonical hosts, escaped paths, streaming limits and timeout cancellation.|OUT, HARD|ureq, rune-http, ICU, Axum|
|ureq|34|Blocking reports, ownership, inbox, notices, health and test calls. HTTP protocol, DER, roots and native TLS.|Blocking adapter to shared codec, 200–400. Keep synchronous callers off async workers where required.|OUT NOW with client|rune-http, reqwest, native-tls|
|rune|42|Window, input, layout, editor, paint, fonts, images, accessibility and platform runtime. 38 internal children and four outside.|AppKit UI rewrite 20,000+ including text, scrolling and accessibility. Matching focus, shaping and painting is hard.|STAYS, core UI|See switches below|
|rune-http|0|Blocking requests, URL parsing, response limits, injected TLS and proxy policy.|Shared HTTP/1 codec plus native adapter, 900–1,400. Keep bounded reads and write retry behavior.|OUT, HARD|ureq, reqwest|
|rune-json|0|Native values, parsing and writing across 59 files. draft.rs and local.rs reject duplicate keys.|Use serde_json and a recursive serde_core visitor for strict reads, 700–1,300. Match key order where visible, numbers and escaped duplicates.|OUT NOW|Keep serde_json and its existing core|
|rune-notify|5|Mac availability and post with id, title, body and sound. Rune alloc, core, motion, objc and libc shared.|UNUserNotificationCenter via objc2, 120–220. Check bundle before posting. Linux runner already skips this.|OUT NOW|Other five stay through Rune|
|rustls|8 test, 16 with build|Loopback TLS servers in runner and native tests. AWS-LC, webpki, key types, zeroization and native build tools.|Use existing native TLS acceptor as in server startup tests, 120–250. Preserve independent client trust and handshake failures.|OUT NOW|rcgen, later platform TLS|
|security-framework|5|Profile generic-password set/get/delete and test cleanup. Core Foundation wrappers, sys bindings, flags and libc.|Three Keychain operations via Security C API, 180–350. Preserve item identity, update and missing-item errors, release results.|OUT NOW|native-tls also uses it|
|serde_json|4|Shared dynamic values, json! construction, parsing and output throughout server, runner, storage and tests. serde_core, itoa, zmij, memchr.|Value, parser, writer and construction API 2,000–3,500. Exact floats, Unicode, nesting and serialized receipt inputs.|STAYS, core data format|Replace rune-json with it|
|sha2|16 direct, 25 union|SHA-256 secrets, receipts, PKCE, migration and plugin IDs, context tokens. Streaming SHA-512 updater. Digest, CPU dispatch, block and type helpers.|CommonCrypto and OpenSSL EVP wrappers 180–320. Preserve streaming and exact bytes.|OUT NOW|JWT uses 0.10 too, PG uses 0.11|
|tempfile|9|Plugin staging and scratch copies plus test files/directories. Random names, rustix and cleanup helpers.|Private create-new files, mkdir with retry and drop guard, 180–350. Preserve same-volume moves and transferred ownership.|OUT NOW|native-tls keeps its own use|
|time|4|UTC logs, RFC3339, parity time shifts, website year, backup names, date arithmetic and retention. Calendar/format helpers.|SystemTime, UTC civil-day conversion and narrow parser/writer, 500–900. Validate offsets, leap dates, precision and pruning boundaries.|OUT NOW|rcgen in tests|
|tokio|12|Runtime, TCP, process IO, timers, signals, sync, spawn, select and joins. Reactor, socket, bytes, pinning, signal and macro support.|Threads, queues and OS event loops 4,000–8,000. Cancellation, backpressure and process shutdown span the whole product.|STAYS, core runtime|Keep even after HTTP and PG|
|tokio-tungstenite|62|Async runner live channel and tests, WSS, text, ping, pong, close. Tokio TLS, futures and WS codec.|Async adapter to common frame state, 250–450. Preserve timers and cancellation.|OUT, HARD|Axum, tungstenite, futures-util|
|tungstenite|45|Blocking native live client, test peers and shared async framing. HTTP parsing, SHA-1, masks, random and errors.|Handshake and frame codec 900–1,500. Partial reads, masking, fragmented UTF-8, interleaved controls and close handshake.|OUT, HARD|Axum and async adapter|

## Order and proof

Each row is one owner's change. Counts come from cumulative reach(cut), including the already assigned work. The second number excludes rune-prefixed names. Lines are estimates, including tests. For each change rerun the locked trees with actual features, build all six programs, and exercise server, storage, runner and Connect on both systems. The proofs below are acceptance checks to run, not results from this review.

|Step|Left / outside Rune|Lines|Risk and proof|
|---|---:|---:|---|
|Baseline|296 / 254|–|Normal Mac edges only|
|0 Already assigned small packages and direct Serde|295 / 253|separate|Only semver falls out now. Check the assigned work independently.|
|1 Test certificates and TLS servers|295 / 253|320–650|Low. Run startup postgres_over_tls, native transport/live and runner worker TLS tests with trusted, wrong-name and expired peers.|
|2 Temporary files|295 / 253|180–350|Low. Run plugin_files staging, failed install, retained destination and cleanup tests. Verify private modes.|
|3 SHA-256 and SHA-512|295 / 253|180–320|Low. Published empty, abc and long input answers, arbitrary chunk splits, Connect PKCE, storage migrations, write_receipts and menu update tests.|
|4 UTC dates|290 / 248|500–900|Medium. Compare logs and fixed-time parity worlds byte for byte. Exercise backup restore, midnight, leap years, offset and retention cutoffs.|
|5 Notifications|289 / 248|120–220|Low. Bundled host and runner title, sound and text. Unbundled executable and Linux stay quiet.|
|6 Login service|288 / 247|80–150|Low. Signed app off, on, approval required, settings link and restart.|
|7 Keychain|288 / 247|180–350|Medium. Profile tests plus read an old test entry, overwrite, delete, repeat and verify separate accounts.|
|8 Native JSON|287 / 247|700–1,300|Medium. Round-trip existing drafts, local connection files, nested escaped duplicates, large IDs and review payloads. Compare native screen recordings.|
|9 MCP bridge and test fixtures|262 / 222|900–1,500|Medium. Run action_bridge, live and live_settings. Replay real harness initialization, tool list, success, error, cancellation, reconnect and session deletion.|
|10 HTTP codec, blocking native and ureq users|256 / 217|1,100–1,800|Medium. Native transport/send, launcher control, host local, runner relay and ownership. Test chunked, truncated, slow and oversized replies and ambiguous writes.|
|11 Async client, URLs and forms|249 / 210|800–1,400|High. Connect tests, join, worker live and parity. Compare IPv6, IDNs, encoded separators, prefixes, redirects, query pairs and trust failures.|
|12 System collation|220 / 181|300–600|High. Compare sorted lists and actual send targets against pinned Rust and old server on both OSes. Include accents, combining forms, case, emoji, punctuation, equal timestamps and IDs.|
|13 Provider tokens|183 / 144|1,300–2,200|High. Run join and provider_logout. Compare accepted claims and refusals with old library for RS/PS 256,384,512, ES256/384 and EdDSA. Include published vectors, bad keys, shared secrets, wrong issuer/audience, expiry, logout and rotated keys.|
|14 Both WS clients and futures helpers|183 / 144|1,200–2,050|High. Test against still-independent Axum server, native live and runner worker. Split frames at every boundary, interleave ping, reconnect and compare delivered events.|
|15 HTTP server and WS upgrade|132 / 93|2,000–3,000|High. Compare server routes and errors, 404/405, body limits, keep-alive, malformed framing, shutdown, slow peers, Connect callback, runner RPC and independent WS clients.|
|16 All PG interfaces|82 / 43|2,350–3,850|High. Storage cluster, postgres, restart and restore. Server startup, TLS modes, concurrent joins, write receipts, worker recovery and parity under contention. Compare latency and connection counts.|
|17 Platform TLS streams|70 / 31|1,500–2,500|High. Repeat test matrix from 1, 10, 11 and 14 with real system roots and test roots, interrupted IO, clean close and abrupt EOF on both OSes.|

Use crates/parity/tests/compare.rs with tools/parity/old-server.mjs and record.sh on the same seeded world. Compare recorded answers and open.txt before and after. Require no new differences. Keep independent raw requests when replacing the parity client's own transport. Use tools/parity/pictures.mjs for painted output, not API proof.

### What actually disappears

* The ten small libraries plus direct serde are modeled as cuts on our edges only. Keeping serde without derive gives a feature change the fixed graph cannot predict. The model assumes no new external Rust package. serde_core, objc2 and native-tls are already reachable where proposed. Enabling additional features or changing targets requires a recount.
* Test TLS removes two native build chains. On native, rustls reaches AWS-LC and rcgen reaches ring. Their combined normal and build closures have 29 versions including both roots and shared children. These are not 29 extra shipping versions. No workspace manifest directly declares a build dependency. The prior normal-build extras autocfg, rustc_version and version_check are outside the 296. Recheck build edges after the crypto cuts.
* MCP frees 25 here, including schema generation, darling, jiff, SSE and UUID. Merely moving macros to tests leaves the protocol stack. The blocking clients free six, then reqwest seven including URL, IDNA, hyper-tls and tower-http. ICU then frees 29. If preserving international hosts requires an IDNA library, count that tree before claiming the saving.
* Token work frees 37 including RSA, curves, key formats and sha2 0.10. Axum still owns both WS crates. Its removal releases 51 including Hyper, Tower, HTTP bodies, SHA-1, tracing, Serde derive and framing. PG still owns futures-util.
* PG releases 50 including stringprep, protocol, types, MD5, SHA-2 0.11, locks, futures, tokio-util and tokio-native-tls. Platform TLS finally frees 12 including tempfile, rustix and the Keychain bindings. These are marginal counts in this order.

### Boundaries that matter

**HTTP.** Share a byte parser and writer. Keep blocking and Tokio IO separate. One thread per idle live subscription is a poor fit. Start MCP on Axum so it can be tested alone. The bridge already owns Actions::call and tool definitions. Preserve Streamable HTTP behavior even if a test accepts plain JSON. Keep the old server as an independent peer until clients work. Own clients are only part of the problem. Connect and join talk to outside providers, and a deployed server can sit behind a proxy. Prove the subset against those peers. Never silently replace URL parsing with a split on slash.

**PostgreSQL.** tools/postgres-mac/build.sh already copies and signs libpq.5.dylib but configure does not enable OpenSSL. Dockerfile.deploy supplies OpenSSL and CAs, not libpq. Verify shipped library loading, Linux runtime dependencies and TLS support before committing to this route. A system library still has a dependency cost. Compare the added Linux packages and Mac signing burden to the removed Rust tree.
Use one owner per connection, blocking or async callers, parameterized execution, simple batches and transaction leases. Map text, nullable text, text arrays, bool, integers and bytea. ChangeJson decodes text. Check inferred parameter types and array escaping against actual queries. I found no database COPY, LISTEN or NOTIFY API use. pg_dump in restore tests is separate.
Do not inherit libpq defaults blindly. database.rs disables TLS by default, requires encryption for allow/prefer/require without verification, distinguishes verify-ca and custom roots, and sets a 30-second connect timeout. Match Unix sockets, password handling, system roots and transaction rollback as well. A custom wire client would also need extended query recovery, SCRAM including normalization and channel binding, authentication alternatives and TLS negotiation. Estimate 3,500–6,000 lines. Prefer the maintained protocol implementation. If the runtime or TLS match fails, keep the drivers until solved.

**Platform choices.** Root ICU comparison is more promising than localized Finder sorting. The image does not explicitly install ICU. Count any new system library and reject changing who receives a message. Keeping pinned ICU after all other cuts leaves 100 / 61. For tokens use only system verification, including Ed25519. If a supported key cannot be checked with matching semantics, retain the existing verifier. For native TLS keep the 82-version stage until platform implementations pass. Replacing validation with weaker checks is never a saving.

## Rune and the final 70

Rune revision 307a983 has defaults off. Remove the explicit uber-shaders option. Both layer-effects and macos-standard-menus through desktop-shell already enable it. This changes zero versions. Keep the other 13 options for these reasons.

* accessibility enables OS adapters. metal-backend supplies the Mac renderer. text-edit enables selection and editing. macos-standard-menus installs automatic Edit and Window menus used by menus.rs. It also pulls desktop-shell options such as grid and terminal support. Consider narrower upstream wiring only after menu and shortcut parity.
* woff2 loads the embedded Space fonts. svg enables vector support and icons. png, jpeg, gif, webp and bmp cover review images. review/tests.rs exercises tiny GIF, BMP, PNG and SVG. inline_page.rs accepts JPEG and WebP too. Acceptance by WebKit alone does not prove native decoding. Add painted JPEG and WebP fixtures before pruning.
* virtual-list gates runtime indexing and virtual focus for sidebar and review rows. layer-effects supplies render-fx for backdrop_blur. Compare scrolling, keyboard focus and translucent surfaces. Compiling the call sites alone proves little.

All 39 remaining Rune packages are the main kit and 38 internal children. They cover runtime, layout, elements, window, host and shell, text, editing, accessibility, fonts, shaping, image and vector codecs, GPU, effects and presentation, plus their support code. The devtools package appears even with defaults off through feature forwarding. Its presence alone does not prove the full developer UI ships.

The other 31 by job, counting each once:

* Rune and OS (4) — bytemuck gives checked byte views for GPU data, procwatch tracks memory and allocation gauges including blur layers, libc supplies platform ABI, raw-window-handle carries the native view. These are Rune's only four external names.
* Mac (8) — objc2 and objc2-encode handle messages and typed methods, block2 owns callbacks, objc2-core-foundation and objc2-foundation supply object types, objc2-app-kit and objc2-web-kit expose UI and browsing, bitflags represents option sets.
* Tokio (12 beyond libc) — tokio schedules, mio and socket2 handle sockets, bytes holds IO buffers, pin-project-lite pins futures, signal-hook-registry and errno handle signals and errors. tokio-macros uses syn, quote, proc-macro2 and unicode-ident for runtime and test attributes. There are 125 tokio::test uses plus production select and join calls. Revisit macro features separately after the driver cut.
* JSON (5) — serde_json and serde_core supply values and visitors, itoa and zmij print integers and floats, memchr scans bytes.
* Markdown (2 beyond shared helpers) — pulldown-cmark parses and unicase compares references. The website's HTML escape helper is outside the six programs.

## Where I disagree

The first audit protected whole frameworks because one part was difficult. Keep signature arithmetic, TLS primitives and database authentication in maintained system code. Own the small pieces that decide how HyperIdle uses them. The largest correction to the proposed rewrite is to try the already shipped PostgreSQL library before writing a wire protocol. The second is to separate the three HTTP changes so a new client and server cannot hide each other's bugs. The third is to leave the runtime and typed Mac bindings alone. Their difficult parts are precisely what the app uses.
