# Local PostgreSQL build for macOS

With Apple Command Line Tools installed, run from the repository root. Choose a destination that does not yet exist.

```sh
tools/postgres-mac/build.sh "$PWD/target/PostgreSQL runtime"
export HI_POSTGRES_BIN="$PWD/target/PostgreSQL runtime/bin"
cargo test --locked -p hyperidle-storage --test cluster --test restart --test restore -- --ignored
```

The script downloads the pinned source, verifies its SHA-256 digest, builds with system tools and moves the runtime out of its temporary build directory. The runtime includes the upstream copyright notice. The tests use private profiles and need no Homebrew server or agent credentials.

The build uses ad hoc signatures; [the release script](../app-mac/README.md#cut-a-release) signs and notarizes. Use `pg_dump -Fc -Z0` for uncompressed custom archives. This build omits zlib, ICU and readline. It serves the two local stores over Unix sockets only.

See [storage experiments](../../plans/phase-2.5/storage.md) for relocation, resource and restore checks.
