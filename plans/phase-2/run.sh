#!/bin/bash
# Run from the repository root on a Mac with an active desktop.
set -euo pipefail
root=$PWD
src=$root/plans/phase-2
mkdir -p node_modules/.cache
tmp=$(mktemp -d "$root/node_modules/.cache/rune-check.XXXXXX")
echo "Results in $tmp"
git archive 3541bbf1df73f25cbb8abee7ec0a56d1b7db0b60 applications/rune-thread | tar -x -C "$tmp"
pilot=$tmp/applications/rune-thread
cat "$src/edit.rs" >> "$pilot/src/tests.rs"
cargo test --release --locked --manifest-path "$pilot/Cargo.toml" phase2_ -- --nocapture --test-threads=1
cd "$tmp"
mkdir audio
cp "$src/audio/index.html" audio/
swiftc "$src/audio/main.swift" -o call
python3 -m http.server 59327 --bind 127.0.0.1 -d audio >http.log 2>&1 &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
sleep 1
kill -0 "$pid"
./call
cp "$src/artifact/host.ts.in" host.ts
for mode in synthetic sample; do
  if [[ $mode == sample ]]; then
    sed -n '/^export const OPTIONS_PAGE =/,/^<\/html>`;/p' "$root/tools/setup/src/demo-world/apps.ts" > sample.ts
    sed 's/POINTER+artifact/POINTER+OPTIONS_PAGE/g;s/x:36,y:36/x:155,y:88/g' host.ts >>sample.ts
    mv sample.ts host.ts
    sed 's/x:44,y:231/x:163,y:179/g' "$src/artifact/probe.swift" >probe.swift
  else
    cp "$src/artifact/probe.swift" .
  fi
  "$root/node_modules/.bin/esbuild" host.ts --bundle --outfile=host.js --minify
  swiftc probe.swift -o view
  ./view > result.json
  if [[ $mode == synthetic ]]; then
    python3 "$src/artifact/verify.py"
  else
    python3 -c 'import json; r=json.load(open("result.json")); assert r["click"]["words"] == r["hover"]["words"] == "Option B"'
  fi
  mv result.json "$mode.json"
  mv after.png "$mode.png"
done
