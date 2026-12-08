#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=$(dirname "$shipment")/..
cp examples/hello.js "$scratch/input.js"
"$shipment" emit-rust "$scratch/input.js" -o "$scratch/project"
cargo build --locked --offline --no-default-features --manifest-path "$scratch/project/Cargo.toml"
CARGO_NET_OFFLINE=true "$shipment" build "$scratch/input.js" -o "$scratch/app"
cp "$scratch/app" "$scratch/previous"
if CARGO=false "$shipment" build "$scratch/input.js" -o "$scratch/app"; then
    echo "shipment accepted a failed Cargo build" >&2
    exit 1
fi
cmp "$scratch/previous" "$scratch/app"
rm "$scratch/input.js"
expected='Hello from JavaScript and Rust!'
[[ $(cd "$scratch" && ./app) == "$expected" ]]
[[ $("$CARGO_TARGET_DIR/debug/ferricjs-program") == "$expected" ]]
printf 'throw new Error("intentional failure");\n' > "$scratch/runtime-error.js"
CARGO_NET_OFFLINE=true "$shipment" build "$scratch/runtime-error.js" -o "$scratch/error-app"
status=0
"$scratch/error-app" 2>"$scratch/diagnostic" || status=$?
[[ $status == 1 ]]
grep -F 'runtime-error.js: uncaught JavaScript error: Error: intentional failure' "$scratch/diagnostic"
