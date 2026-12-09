#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="$scratch/target"
cp -R tests/conformance/modules "$scratch/source"
entry="$scratch/source/entry.mjs"

node "$entry" > "$scratch/expected"
"$shipment" emit-rust "$entry" -o "$scratch/project" | grep -F '(direct Rust compilation)'
cargo tree --locked --offline --manifest-path "$scratch/project/Cargo.toml" > "$scratch/tree"
if grep -qi boa "$scratch/tree"; then
    echo 'Native module output unexpectedly depends on Boa.' >&2
    exit 1
fi
"$shipment" build "$entry" -o "$scratch/program" | grep -F '(direct Rust compilation)'

printf 'import { missing } from "./counter.mjs";\n' > "$scratch/source/broken.mjs"
if "$shipment" build "$scratch/source/broken.mjs" -o "$scratch/program" 2> "$scratch/diagnostic"; then
    echo 'Native build unexpectedly accepted an absent export.' >&2
    exit 1
fi
grep -F 'could not find export `missing`' "$scratch/diagnostic"
rm -r "$scratch/source" "$scratch/project"
docker run --rm --network none \
    --mount "type=bind,source=$scratch/program,target=/native,readonly" \
    ubuntu:24.04 /native > "$scratch/actual"
cmp "$scratch/expected" "$scratch/actual"
