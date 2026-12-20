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
let enabled = false;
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
enabled = !enabled;
console.log(enabled);
const zero = -0;
console.log(zero);
console.log(0 / 0);
if (total < 0 && mark() === 1) console.log("unexpected");
function mark() {
    console.log("short-circuit broken");
    return 1;
}
JS
"$shipment" emit-rust "$scratch/input.js" -o "$scratch/typed"
"$shipment" emit-rust --no-type-specialization "$scratch/input.js" -o "$scratch/general"
grep -Eq 'let mut v[0-9]+: (f64|i64)' "$scratch/typed/src/main.rs"
grep -Eq 'let mut v[0-9]+: bool' "$scratch/typed/src/main.rs"
if grep -Eq 'let mut v[0-9]+: (f64|i64)' "$scratch/general/src/main.rs"; then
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
if (false) sum();
console.log(sum(6));
console.log(identity(3));
console.log(identity("mixed"));
JS
"$shipment" emit-rust "$scratch/recursive.js" -o "$scratch/recursive"
grep -Eq 'fn f[0-9]+\(mut v[0-9]+: f64\) -> JsResult<f64>|fn f[0-9]+\(mut v[0-9]+: i64\) -> JsResult<i64>' "$scratch/recursive/src/main.rs"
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

cat > "$scratch/arrays.js" <<'JS'
function overwrite(target, key, value) {
    target[key] = value;
}
const values = [1, -0, 3];
const alias = values;
console.log(values[1]);
console.log(values[3] === undefined);
overwrite({}, 1, 42);
overwrite(alias, 1, "mixed");
console.log(values[1]);
console.log(values === alias);
values[5] = 9;
console.log(alias.length);
console.log(alias[4] === undefined);
console.log(alias[5]);
const wrapper = {values: alias};
const wrapperAlias = wrapper;
wrapperAlias.values[0] = 12;
console.log(wrapper.values[0]);
const sparse = [2, 3];
const sparseAlias = sparse;
sparseAlias[4] = 9;
console.log(sparse.length);
console.log(sparse[2] === undefined);
console.log(sparse[-0]);
console.log(sparse[4]);
JS
"$shipment" emit-rust "$scratch/arrays.js" -o "$scratch/arrays"
grep -F 'runtime::ArrayHandle::packed' "$scratch/arrays/src/main.rs"
grep -E '\.get_numeric(_int)?\(' "$scratch/arrays/src/main.rs"
for mode in typed general; do
    flags=()
    if [[ $mode = general ]]; then flags+=(--no-type-specialization); fi
    "$shipment" build "${flags[@]}" "$scratch/arrays.js" -o "$scratch/$mode-arrays"
    "$scratch/$mode-arrays" > "$scratch/$mode-arrays.out"
done
node "$scratch/arrays.js" > "$scratch/expected-arrays"
cmp "$scratch/expected-arrays" "$scratch/typed-arrays.out"
cmp "$scratch/expected-arrays" "$scratch/general-arrays.out"

cat > "$scratch/array-methods.js" <<'JS'
const row = [10, 20];
const matrix = [];
console.log(matrix.push(row));
console.log(matrix.slice(0, 1)[0] === row);
console.log(matrix.pop() === row);
const observed = [1, 2];
const observedAlias = observed;
function overridePush() {
    observedAlias.push = () => 99;
    return 3;
}
console.log(observed.push(overridePush()));
console.log(observed.push(4));
console.log(observed.length);
JS
node "$scratch/array-methods.js" > "$scratch/array-methods.expected"
for mode in typed general; do
    flags=(--aot-only)
    if [[ $mode = general ]]; then flags+=(--no-type-specialization); fi
    "$shipment" build "${flags[@]}" "$scratch/array-methods.js" -o "$scratch/$mode-array-methods"
    "$scratch/$mode-array-methods" > "$scratch/$mode-array-methods.out"
    cmp "$scratch/array-methods.expected" "$scratch/$mode-array-methods.out"
done

"$shipment" emit-rust examples/algorithms/shortest-route.js -o "$scratch/route"
# Search is the first generated declaration in this source file.
awk '/^fn / { if (++function_count == 2) exit } function_count'     "$scratch/route/src/main.rs" > "$scratch/search.rs"
grep -E 'fn f[0-9]+\(.*ArrayHandle.*f64' "$scratch/search.rs"
"$shipment" build --aot-only examples/algorithms/shortest-route.js -o "$scratch/route-bin"
node benchmarks/reference.cjs examples/algorithms/shortest-route.js < examples/algorithms/routes.txt > "$scratch/route.expected"
"$scratch/route-bin" < examples/algorithms/routes.txt > "$scratch/route.out"
cmp "$scratch/route.expected" "$scratch/route.out"
