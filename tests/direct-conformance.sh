#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
node=$(command -v node)
[[ $("$node" --version) == v24.21.0 ]] || {
    echo "Run the direct conformance comparison with Node.js v24.21.0." >&2
    exit 1
}
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="$scratch/target"

compare() {
    local fixture=$1 mode=$2 node_status=0 native_status=0
    local source="tests/conformance/$fixture.js"

    # The reference host formats an uncaught primitive the same way as the
    # native CLI so stderr, output produced before the throw, and status compare.
    "$node" -e '
        const fs = require("node:fs");
        const vm = require("node:vm");
        const file = process.argv[1];
        try {
            vm.runInNewContext(fs.readFileSync(file, "utf8"), {console}, {filename: file});
        } catch (error) {
            console.error(String(error));
            process.exitCode = 1;
        }
    ' "$source" > "$scratch/node.out" 2> "$scratch/node.err" || node_status=$?

    local flags=(--aot-only)
    if [[ $mode == general ]]; then flags+=(--no-type-specialization); fi
    "$shipment" build "$source" "${flags[@]}" -o "$scratch/direct" |
        grep -F '(direct Rust compilation)'
    PATH= "$scratch/direct" > "$scratch/native.out" 2> "$scratch/native.err" || native_status=$?
    [[ $native_status == "$node_status" ]]
    if [[ $fixture == throw ]]; then
        [[ $native_status == 1 ]]
        grep -Fx 'sentinel exception' "$scratch/native.err"
    else
        [[ $native_status == 0 ]]
    fi
    cmp "$scratch/node.out" "$scratch/native.out"
    cmp "$scratch/node.err" "$scratch/native.err"
}

for mode in specialized general; do
    compare values "$mode"
    compare completion "$mode"
    compare closures "$mode"
    compare function-bindings "$mode"
    compare parameter-initializers "$mode"
    compare receivers "$mode"
    compare constructors "$mode"
    compare harness-builtins "$mode"
    compare errors "$mode"
    compare function-prototype "$mode"
    compare var-bindings "$mode"
    compare global-references "$mode"
    compare control-flow "$mode"
    compare properties "$mode"
    compare property-descriptors "$mode"
    compare object-enumeration "$mode"
    compare json-parse "$mode"
    compare accessors "$mode"
    compare loose-equality "$mode"
    compare object-constructor "$mode"
    compare object-integrity "$mode"
    compare array-properties "$mode"
    compare array-descriptors "$mode"
    compare sparse-arrays "$mode"
    compare number-predicates "$mode"
    compare delete "$mode"
    compare prototypes "$mode"
    compare async "$mode"
    compare throw "$mode"
done

cp "$scratch/direct" "$scratch/original"
printf '\nconst generator = function * () { yield 1; };\n' > "$scratch/unsupported.js"
if "$shipment" build "$scratch/unsupported.js" --aot-only -o "$scratch/direct" 2> "$scratch/error"; then
    echo 'Native build unexpectedly accepted a generator function.' >&2
    exit 1
fi
grep -E 'unsupported\.js: direct compilation unavailable: line 2, col [0-9]+' "$scratch/error"
cmp "$scratch/original" "$scratch/direct"

printf 'let broken = ;\n' > "$scratch/invalid.js"
if "$shipment" build "$scratch/invalid.js" --aot-only -o "$scratch/direct" 2> "$scratch/error"; then
    echo 'Native build unexpectedly accepted invalid syntax.' >&2
    exit 1
fi
grep -E 'invalid\.js: Boa parse error: SyntaxError:' "$scratch/error"
cmp "$scratch/original" "$scratch/direct"

"$shipment" emit-rust tests/conformance/values.js -o "$scratch/project" |
    grep -F '(direct Rust compilation)'
cargo tree --locked --offline --manifest-path "$scratch/project/Cargo.toml" > "$scratch/dependencies"
if grep -Eq '^.*\bboa([_ -]|$)' "$scratch/dependencies"; then
    echo 'Generated direct project unexpectedly depends on Boa.' >&2
    exit 1
fi

cat > "$scratch/prelude.js" <<'JS'
const beforeEntry = typeof entryBinding;
var preludeVar = 1;
function preludeFunction() {
    return this === globalThis && entryBinding === 7;
}
JS
cat > "$scratch/entry.js" <<'JS'
"use strict";
let entryBinding = 7;
function entryFunction() { return this; }
globalThis.preludeVar = 2;
console.log(beforeEntry === "undefined" && preludeFunction() && entryFunction() === undefined
    && preludeVar === 2 && globalThis.preludeFunction === preludeFunction
    && !Object.prototype.hasOwnProperty.call(globalThis, "entryBinding"));
JS
"$shipment" build "$scratch/entry.js" --test-script "$scratch/prelude.js" -o "$scratch/direct" |
    grep -F '(direct Rust compilation)'
PATH= "$scratch/direct" > "$scratch/native.out"
grep -Fx true "$scratch/native.out"
