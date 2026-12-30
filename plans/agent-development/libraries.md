# Every outside package, and why it is here

The rule is in CLAUDE.md, "Dependencies": build it ourselves; a package needs a reason, and its whole tree counts. The owner's measure (2026-12-29): "10k lines is not bad, the relevant part is what does it take to optimize and make that code robust … Stuff that is core to rust and the runtime like std & Tokio is more acceptable than bloated libraries and drivers where we use tiny pieces, or just tiny scripts."

At a4ed7c529 (2026-12-30), we counted outside package versions once across the six Mac programs, then separately for each Linux program. Start is the count recorded at 246ab3dfb. We used `cargo tree --locked -e normal` for Apple silicon and GNU Linux (both arm64 and x86-64). This counts compiler macros too. Adding build dependencies on Linux adds five more (`cc`, `find-msvc-tools`, `shlex`, `pkg-config`, `vcpkg`). Workspace metadata combines features and gives 135 on Mac, including six absent from the six programs' tree.

Lines count Rust under each package's `src` across all systems, excluding blank lines and lines starting with `//`. File counts include tests and count explicit package paths under `applications` and `crates`. Replacement sizes are estimates.

| | Start | Now | With `libpq` (open question) |
|---|---:|---:|---:|
| Mac app, all packages | 296 | **129** | 82 |
| of them Rune, our UI kit | 42 | 40 | 40 |
| of them others | 254 | **89** | 42 |
| Company server on Linux | – | 76 | about 30 |
| Agent runner on Linux | – | 75 | about 30 |

## The packages we name ourselves

“Brings” counts other packages below a row, excluding the names in that row. “Alone” counts everything lost if we stop naming the whole row, including the packages themselves. Both use today's Mac features. The last column above also allows for Cargo switching off one feature when the database client goes.

| Package | What it does for us | Special? | How much we use | Lines | Brings / alone | Alternatives | Verdict |
|---|---|---|---|---:|---:|---|---|
| **rune** | The window: layout, text, drawing, input, screen reader, pictures | Yes. A whole UI kit | 115 files ([options](../rust-parity/rune-options.md)) | 968,000, other Rune parts 1,839,001 | 43 / 40 | AppKit by hand: the whole app again | core |
| **rune-codecs** | How often a GIF repeats | No, one call | One function and one repeat value in one file. Rune brings it anyway | 6,000 | 1 / 0 | none needed | no extra package |
| **tokio** | Runs everything that waits: network, child programs, timers, signals | Yes. Schedules work across threads | 118 files | 53,000 | 12 / 0 | threads and `kqueue`/`epoll` by hand, 10,000–17,000 lines | core |
| **serde_json** | Reads and writes JSON, the language between all our programs | Exact numbers and broken input are easy to get wrong | Much: 248 files | 13,000 | 4 / 4 | our own, 2,000–3,500 lines | core |
| **httparse** | Reads the first lines of an HTTP message | It reads what strangers send | Request and response headers and chunk sizes in one file | 3,000 | 0 / 1 | our own parser | core of `crates/http`, everything around it is ours |
| **native-tls** | Encryption: Apple's own on the Mac, OpenSSL on Linux | Yes, security work | 10 files. Clients, plus servers in tests | 2,400 | 14 / 0 | Apple's and OpenSSL's functions directly, about 1,500–2,500 lines | stays (owner) |
| **tokio-native-tls** | Lets Tokio wait for encrypted reads and writes | No, 285 lines | Client connector and stream in one file | 285 | 26 / 0 | our own stream | stays, see below |
| **security-framework** | Passwords in the Mac's Keychain | Security work | Three calls; `native-tls` brings it anyway | 7,700 | 5 / 0 | three system calls by hand | no extra package |
| **libc** | Names of the system's functions | Wrong ones break silently | 28 files | 117,000 | 0 / 0 | write each by hand | core; Tokio and Rune need it |
| **objc2**, **objc2-foundation**, **objc2-app-kit**, **objc2-web-kit**, **block2** | Talking to macOS: menu bar icon, menus, spelling, notices, start at login, web pages in reviews, sound | Ownership and threads across two languages are easy to get wrong | 16 files across six crates. We choose groups of classes | 185,721 | 4 / 4 | Objective-C files of our own, 3,000–5,000 lines | see below |
| **raw-window-handle** | Hands the window from Rune to the web page view | No | Three handle types in four viewer files. Rune supplies the handle | 750 | 0 / 0 | none, Rune's interface | no extra package |
| **postgres**, **tokio-postgres**, **postgres-native-tls** | The database client | A protocol with sign-in and encryption | 130 files name one or both clients. One names the TLS adapter | 8,700 | 74 / 46 | **PostgreSQL's own `libpq`**, already in our Mac app, with a thin layer of ours | open, below |

## What they bring

With `libpq` we expect 42 outside Rune. Here is each once.

- **Runtime (13)** includes `tokio`, `tokio-macros`, `syn`, `quote`, `proc-macro2`, `unicode-ident`, `mio`, `socket2`, `bytes`, `pin-project-lite`, `signal-hook-registry`, `errno`, `libc`. Keep the network, pipes, signals, timers, channels and thread pool. Replacing our `libc` calls with declarations saves nothing. Tokio and Rune both need it.
- **Messages (6)** use `httparse`, `serde_json`, `serde_core`, `itoa`, `zmij`, `memchr`. These parse HTTP, read and write JSON, convert numbers and scan bytes. No unused format to turn off.
- **Encryption (13)** needs `native-tls`, `tokio-native-tls`, `security-framework`, `security-framework-sys`, `core-foundation`, `core-foundation-sys`, shared `bitflags`, and the six below. Linux uses `openssl`, `openssl-sys`, `openssl-macros`, `openssl-probe`, `foreign-types` and `foreign-types-shared` with the system libraries. Linux also keeps `log` and `cfg-if`.
- **Mac bindings (7)** are the five in the table plus `objc2-core-foundation` and `objc2-encode`.
- **Rune's other three** are `bytemuck`, `procwatch` and `raw-window-handle`. Keep them with the window.

**Tokio macros.** Both server and runner use `select!` and `join!` in production. Tokio 1.55 gates both behind `macros`. Replacing just `#[tokio::main]` saves nothing. Rewriting the races and joins risks changing which work finishes on shutdown. It saves only `tokio-macros` today. The database client's `async-trait` needs the other four compiler packages. After a switch to `libpq` all five could go on Mac, but Linux still needs those four for `openssl-macros`. Keep them.

**Encrypted streams.** The database adapter already needs `tokio-native-tls`. Even after switching to `libpq`, keep `tokio-native-tls`. Its `AllowStd` temporarily lends a raw pointer to Tokio's task context, translates a blocked read or write into a wait and resumes unfinished handshakes. A copy leaves us maintaining that unsafe code. A blocking connection changes how cancellation works.

**Temporary files.** On Mac, `native-tls` 0.2.18 imports identities through a temporary Keychain (`src/imp/security_framework.rs`). Our tests use that path. Its manifest always asks for `tempfile` with defaults, bringing `rustix`, `fastrand`, `getrandom`, `once_cell` and `cfg-if`. We cannot turn off another package's defaults from here. Keep all six. No verified drop-in version removes this requirement.

**Mac bindings.** Keep all seven, 218,920 lines including the two indirect packages. Today only four would go. The database client reaches the other three through `whoami` and `objc2-system-configuration`. Even without the database, both encryption and temporary files keep `bitflags`.

Rune's `rune-objc` 0.1.0 at `307a983` publicly offers retained and weak objects, copied blocks, menus and spelling. We could depend on that revision directly. Its class builder takes unsafe function pointers and hand-written method signatures. It lacks our WebKit bindings and the main-thread proof we pass to AppKit. We define eight classes outside the two in preview tests, including delegates that receive calls after Rust returns. We would have to check argument types, object lifetimes, callback threads and cleanup ourselves. Neither setup automatically catches Objective-C exceptions here. We found no promise that Rune will keep this interface across revisions.

Allow roughly 2,000–4,000 lines to port and check those calls on Rune, or 3,000–5,000 with our own Objective-C declarations and callbacks. Test closing windows during navigation, microphone permission, repeated callbacks and release of delegates on the main thread. Moving just menus and spelling saves no package.

**Rune options.** At this revision `full-runtime` brings `rune-devtools` and `rune-vector` even with the developer tools off. `text-full` brings `rune-justify`. Neither media package nor `rune-cpu-boot` is in the shipped tree. Both Mac menus and the file picker enable `desktop-shell`, which enables `uber-shaders`. We no longer name it ourselves; the resolved features are the same as before.

**Database.** The 46 that leave today's Mac tree together are the three in the table and these 43. The driver requests them through its protocol, sign-in, runtime and system lookup code. No switch on our three packages removes those jobs while keeping today's connections.

- `postgres-protocol`, `postgres-types`, `fallible-iterator`, `byteorder`, `base64`, `percent-encoding`, `stringprep`, `unicode-bidi`, `unicode-normalization`, `unicode-properties`, `tinyvec`.
- `rand`, `chacha20`, `sha2`, `md-5`, `hmac`, `digest`, `block-buffer`, `cmov`, `const-oid`, `cpufeatures`, `crypto-common`, `ctutils`, `hybrid-array`, `typenum`.
- `futures-channel`, `futures-core`, `futures-sink`, `futures-task`, `futures-util`, `async-trait`, `tokio-util`, `parking_lot`, `parking_lot_core`, `lock_api`, `scopeguard`, `smallvec`, `phf`, `phf_shared`, `siphasher`, `whoami`, `objc2-system-configuration`, `log`.

The expected 47th is `rand_core`. Only `rand` asks for `getrandom/sys_rng`. The HTTP crate's tree shows `tempfile` using `getrandom` without it. Recount after the switch.

## Open: the database client

A trial (T-ywmedm) ran our own thin layer over `libpq` against today's client. Against it speaks that the `libpq` in the Mac app is built without encryption: a server on a Mac could then not reach a database on another computer over an encrypted line. On Linux the system's `libpq` can. The current Dockerfile does not install it. Before switching, count the added image packages and size, test encrypted remote connections on both systems, and compare transaction rollback, concurrent reads and shutdown against today's driver. The owner decides.

## No longer named directly

Our own code or the system's does what these did:

- `axum`, `reqwest`, `ureq`, `rune-http`, `rmcp`, `url`: `crates/http` and the runner's tool connection.
- `tungstenite`, `tokio-tungstenite`, `futures-util` (ours; the database client still brings it): `crates/http/src/websocket.rs`.
- `jsonwebtoken`, `sha2`, `sha1`, `subtle`: rules in `crates/server/src/login_token.rs`, the arithmetic in Security.framework and OpenSSL's libcrypto.
- `icu_collator`: the system's ICU.
- `pulldown-cmark`: `crates/editor/src/markdown`, which follows the old app's reader.
- `serde` with its derive, `rune-json`, `rune-notify`, `objc2-service-management`, `uuid`, `semver`, `base64`, `getrandom`, `percent-encoding`, `socket2`, `rustix`, `tempfile`, `time`, `tokio-util`: short code of our own, mostly in `crates/domain`. In tests `rcgen` and `rustls`.
