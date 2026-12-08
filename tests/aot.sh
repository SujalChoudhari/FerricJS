#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=$(dirname "$shipment")/..

"$shipment" emit-rust examples/aot/numbers.js -o "$scratch/project" | grep -F 'direct Rust compilation'
cargo tree --locked --offline --manifest-path "$scratch/project/Cargo.toml" > "$scratch/tree"
if grep -qi 'boa' "$scratch/tree"; then
    echo 'Direct build unexpectedly depends on Boa' >&2
    exit 1
fi

cargo build --locked --offline --manifest-path "$scratch/project/Cargo.toml"
"$CARGO_TARGET_DIR/debug/ferricjs-program" > "$scratch/emitted.out"

"$shipment" build examples/aot/numbers.js --aot-only -o "$scratch/direct" | grep -F 'direct Rust compilation'
"$scratch/direct" > "$scratch/direct.out"
cmp "$scratch/emitted.out" "$scratch/direct.out"

node examples/aot/numbers.js > "$scratch/reference.out"
cmp "$scratch/reference.out" "$scratch/direct.out"

printf '[];\n' > "$scratch/runtime.js"
cat examples/aot/numbers.js >> "$scratch/runtime.js"
"$shipment" build "$scratch/runtime.js" -o "$scratch/runtime" | grep -F 'embedded Boa runtime'
"$scratch/runtime" > "$scratch/runtime.out"
cmp "$scratch/runtime.out" "$scratch/direct.out"

if "$shipment" build "$scratch/runtime.js" --aot-only -o "$scratch/direct" 2>"$scratch/aot-error"; then
    echo 'Direct-only build unexpectedly accepted an array' >&2
    exit 1
fi
grep -F 'line 1, col 1: array literals require the embedded runtime' "$scratch/aot-error"
"$scratch/direct" > "$scratch/preserved.out"
cmp "$scratch/direct.out" "$scratch/preserved.out"
