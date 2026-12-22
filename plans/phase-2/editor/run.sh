#!/bin/bash
set -eu
root=$(git rev-parse --show-toplevel)
src=$root/plans/phase-2/editor
cd "$root"
mkdir -p node_modules/.cache
tmp=$(mktemp -d "$root/node_modules/.cache/editor.XXXXXX")
git archive 3541bbf1df73f25cbb8abee7ec0a56d1b7db0b60 applications/rune-thread | tar -x -C "$tmp"
node -e 'const src=require("node:fs").readFileSync("tools/setup/src/demo-world/documents.ts","utf8"); process.stdout.write(JSON.parse(src.split("export const TEN_DAYS_BODY =")[1].split(";")[0]))' > "$tmp/original.md"
cd "$tmp/applications/rune-thread"
echo "$tmp"
cp "$src/editor.rs" src/main.rs
cp "$src/tests.rs" src/tests.rs
cp "$tmp/original.md" src/original.md
cargo test --release --locked
if [[ ${1:-} == open ]]; then cargo run --release --locked; fi
