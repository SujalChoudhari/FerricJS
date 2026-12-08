#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=$(dirname "$shipment")/..
cp examples/hello.js "$scratch/input.js"
"$shipment" emit-rust --embedded "$scratch/input.js" -o "$scratch/project"
cargo build --locked --offline --no-default-features --manifest-path "$scratch/project/Cargo.toml"
CARGO_NET_OFFLINE=true "$shipment" build --embedded "$scratch/input.js" -o "$scratch/app"
cp "$scratch/app" "$scratch/previous"
if CARGO=false "$shipment" build --embedded "$scratch/input.js" -o "$scratch/app"; then
    echo "shipment accepted a failed Cargo build" >&2
    exit 1
fi
cmp "$scratch/previous" "$scratch/app"
rm "$scratch/input.js"
expected='Hello from JavaScript and Rust!'
[[ $(cd "$scratch" && ./app) == "$expected" ]]
[[ $("$CARGO_TARGET_DIR/debug/ferricjs-program") == "$expected" ]]
printf 'throw new Error("intentional failure");\n' > "$scratch/runtime-error.js"
CARGO_NET_OFFLINE=true "$shipment" build --embedded "$scratch/runtime-error.js" -o "$scratch/error-app"
status=0
"$scratch/error-app" 2>"$scratch/diagnostic" || status=$?
[[ $status == 1 ]]
grep -F 'runtime-error.js: uncaught JavaScript error: Error: intentional failure' "$scratch/diagnostic"

cp -r examples/modules "$scratch/modules"
"$shipment" build --embedded "$scratch/modules/main.mjs" -o "$scratch/modules-app"
rm -r "$scratch/modules"
"$scratch/modules-app" >"$scratch/module-out" 2>"$scratch/module-err"
printf 'counter initialized\nlive binding: 2\npromise: 2\n' > "$scratch/expected-out"
printf 'diagnostic: example\n' > "$scratch/expected-err"
cmp "$scratch/expected-out" "$scratch/module-out"
cmp "$scratch/expected-err" "$scratch/module-err"
printf 'await Promise.reject(new Error("entry rejected"));\n' > "$scratch/rejected.mjs"
"$shipment" build --embedded "$scratch/rejected.mjs" -o "$scratch/rejected-app"
status=0
"$scratch/rejected-app" 2>"$scratch/rejected-err" || status=$?
[[ $status == 1 ]]
grep -F 'entry rejected' "$scratch/rejected-err"
printf 'export const value = 1;\n' > "$scratch/outside.mjs"
printf 'await import("./outside.mjs");\n' > "$scratch/dynamic.mjs"
"$shipment" build --embedded "$scratch/dynamic.mjs" -o "$scratch/dynamic-app"
status=0
"$scratch/dynamic-app" 2>"$scratch/dynamic-err" || status=$?
[[ $status == 1 ]]
grep -F 'Module could not be found' "$scratch/dynamic-err"
