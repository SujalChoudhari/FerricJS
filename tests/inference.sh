#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=$(dirname "$shipment")/..

cat > "$scratch/input.js" <<'JS'
let i = 0;
let total = 0;
let mixed = 1;
while (i < 4) {
    total = total + i;
    if (i === 2) {
        mixed = "x";
    } else {
        mixed = mixed + 1;
    }
    i = i + 1;
}
console.log(total);
console.log(mixed);
const zero = -0;
console.log(zero);
JS
"$shipment" emit-rust "$scratch/input.js" -o "$scratch/typed"
"$shipment" emit-rust --no-type-specialization "$scratch/input.js" -o "$scratch/general"
grep -Eq 'let mut v[0-9]+: f64' "$scratch/typed/src/main.rs"
if grep -Eq 'let mut v[0-9]+: f64' "$scratch/general/src/main.rs"; then
    echo "Generic lowering unexpectedly specialized a binding" >&2
    exit 1
fi
grep -F 'runtime::add(' "$scratch/typed/src/main.rs"
"$shipment" build "$scratch/input.js" -o "$scratch/typed-bin"
"$shipment" build --no-type-specialization "$scratch/input.js" -o "$scratch/general-bin"
node "$scratch/input.js" > "$scratch/expected"
"$scratch/typed-bin" > "$scratch/typed.out"
"$scratch/general-bin" > "$scratch/general.out"
cmp "$scratch/expected" "$scratch/typed.out"
cmp "$scratch/expected" "$scratch/general.out"

cat > "$scratch/recursive.js" <<'JS'
function sum(n) {
    if (n === 0) return 0;
    return n + sum(n - 1);
}
function identity(value) {
    return value;
}
console.log(sum(6));
console.log(identity(3));
console.log(identity("mixed"));
JS
"$shipment" emit-rust "$scratch/recursive.js" -o "$scratch/recursive"
grep -Eq 'fn f[0-9]+\(mut v[0-9]+: f64\) -> JsResult<f64>' "$scratch/recursive/src/main.rs"
grep -Eq 'fn f[0-9]+\(mut v[0-9]+: Value\) -> JsResult<Value>' "$scratch/recursive/src/main.rs"
for mode in typed general; do
    flags=()
    if [[ $mode = general ]]; then flags+=(--no-type-specialization); fi
    "$shipment" build "${flags[@]}" "$scratch/recursive.js" -o "$scratch/$mode-recursive"
    "$scratch/$mode-recursive" > "$scratch/$mode-recursive.out"
done
node "$scratch/recursive.js" > "$scratch/expected-recursive"
cmp "$scratch/expected-recursive" "$scratch/typed-recursive.out"
cmp "$scratch/expected-recursive" "$scratch/general-recursive.out"
