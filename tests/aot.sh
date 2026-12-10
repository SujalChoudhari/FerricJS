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

printf 'const unused = function * () { yield 0; };\n' > "$scratch/runtime.js"
cat examples/aot/numbers.js >> "$scratch/runtime.js"
"$shipment" build --embedded "$scratch/runtime.js" -o "$scratch/runtime" | grep -F 'embedded Boa runtime'
"$scratch/runtime" > "$scratch/runtime.out"
cmp "$scratch/runtime.out" "$scratch/direct.out"

if "$shipment" build "$scratch/runtime.js" --aot-only -o "$scratch/direct" 2>"$scratch/aot-error"; then
    echo 'Direct-only build unexpectedly accepted a generator function' >&2
    exit 1
fi
grep -E 'line 1, col [0-9]+: expression is outside the native subset' "$scratch/aot-error"
"$scratch/direct" > "$scratch/preserved.out"
cmp "$scratch/direct.out" "$scratch/preserved.out"

if "$shipment" build "$scratch/runtime.js" -o "$scratch/direct" 2>"$scratch/default-error"; then
    echo 'Default build silently selected Boa' >&2
    exit 1
fi
grep -F 'direct compilation unavailable' "$scratch/default-error"
"$scratch/direct" > "$scratch/preserved.out"
cmp "$scratch/direct.out" "$scratch/preserved.out"

cat > "$scratch/values.js" <<'JS'
function extend(item, text) {
    const alias = item.values;
    alias.push(text);
    return alias === item.values;
}
const item = {values: []};
console.log(extend(item, "stars"));
console.log(item.values[0] + ":" + item.values.length);
console.log("★✨🌟".length);
console.log("🌟"[0] === "\ud83c");
JS
"$shipment" build "$scratch/values.js" -o "$scratch/values" | grep -F 'direct Rust compilation'
"$scratch/values" > "$scratch/values.out"
node "$scratch/values.js" > "$scratch/values.reference"
cmp "$scratch/values.reference" "$scratch/values.out"

cat > "$scratch/vm.js" <<'JS'
const x = 10;
console.log(eval("x * 3 + 7"));
console.log((0, eval)("20 + 22"));
const fn = new Function("a", "b", "return (a * 3 + b) % 1000000007;");
console.log(fn(10, 5));
console.log(fn.toString().includes("return (a * 3 + b)"));
JS
if "$shipment" build "$scratch/vm.js" --aot-only -o "$scratch/vm-aot-only" 2>"$scratch/vm-aot-error"; then
    echo 'AOT-only build unexpectedly accepted eval/Function' >&2
    exit 1
fi
"$shipment" build "$scratch/vm.js" -o "$scratch/vm-bin" | grep -F 'direct Rust compilation + FerricVM'
"$scratch/vm-bin" > "$scratch/vm.out"
node "$scratch/vm.js" > "$scratch/vm.reference"
cmp "$scratch/vm.reference" "$scratch/vm.out"
