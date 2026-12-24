# Build HyperIdle

Install Xcode Command Line Tools and Rust 1.100.1 with rustfmt. Use macOS 14 or later.

```sh
git clone --branch rust https://github.com/idle-builders/hyperidle.git
cd hyperidle
export MACOSX_DEPLOYMENT_TARGET=14.0
cargo build --locked --workspace
tools/postgres-mac/build.sh "$PWD/target/PostgreSQL runtime"
tools/app-mac/build.sh "$PWD/target/PostgreSQL runtime"
open "$PWD/target/HyperIdle Development.app"
```

The PostgreSQL build downloads pinned source and verifies the checksum. Both packaging scripts expect fresh output paths. See [Laptop](../../deployment/laptop.md) for profile locations.
