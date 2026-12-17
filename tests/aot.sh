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

"$shipment" build "$scratch/runtime.js" --aot-only -o "$scratch/gen-aot" | grep -F 'direct Rust compilation'
"$scratch/gen-aot" > "$scratch/gen-aot.out"
cmp "$scratch/runtime.out" "$scratch/gen-aot.out"

cat <<'EOF' > "$scratch/eval-only.js"
console.log(eval('1 + 2'));
EOF
if "$shipment" build "$scratch/eval-only.js" --aot-only -o "$scratch/direct" 2>"$scratch/aot-error"; then
    echo 'Direct-only build unexpectedly accepted eval()' >&2
    exit 1
fi
grep -E 'runtime-created JavaScript source|direct call requires' "$scratch/aot-error"
"$scratch/direct" > "$scratch/preserved.out"
cmp "$scratch/direct.out" "$scratch/preserved.out"

cat <<'EOF' > "$scratch/unsupported.js"
Function("return 1")()
EOF
if "$shipment" build "$scratch/unsupported.js" --aot-only -o "$scratch/direct" 2>"$scratch/function-aot-error"; then
    echo 'Direct-only build unexpectedly accepted Function()' >&2
    exit 1
fi
grep -F 'runtime-created JavaScript source' "$scratch/function-aot-error"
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
const target = {first: 1, second: 2};
function remove(code) {
    return eval(code);
}
console.log(remove("delete target.first"));
console.log(remove("delete target['second']"));
console.log(Object.keys(target).length);
console.log(eval("new Number('3').valueOf()"));
console.log(eval("new Boolean(false).valueOf()"));
console.log(eval("Number.POSITIVE_INFINITY === Infinity"));
console.log(eval("Object('x').valueOf()"));
console.log(eval("Object.getPrototypeOf(new Boolean(false)) === Boolean.prototype"));
console.log(eval("var parent = {}; Object.defineProperty(parent, 'x', {value: 3}); var item = {__proto__: parent}; item.x = 4; item.x"));
const getter = function () { return this.own; };
const setter = function (v) { this.own = v; };
console.log(eval("var proto = {}; Object.defineProperty(proto, 'x', { get: getter, set: setter }); var holder = {__proto__: proto, own: 3}; holder.x = 8; holder.x"));
console.log(eval("[] == ''"));
console.log(eval("0 != null"));
console.log(eval("JSON.parse('[2,3]')[1]"));
JS
if "$shipment" build "$scratch/vm.js" --aot-only -o "$scratch/vm-aot-only" 2>"$scratch/vm-aot-error"; then
    echo 'AOT-only build unexpectedly accepted eval/Function' >&2
    exit 1
fi
"$shipment" build "$scratch/vm.js" -o "$scratch/vm-bin" | grep -F 'direct Rust compilation + FerricVM'
"$scratch/vm-bin" > "$scratch/vm.out"
node "$scratch/vm.js" > "$scratch/vm.reference"
cmp "$scratch/vm.reference" "$scratch/vm.out"

# Precompiled --vm generator without boa_parser
"$shipment" emit-rust --vm "$scratch/runtime.js" -o "$scratch/vm-precompiled" | grep -F 'direct Rust compilation + FerricVM'
cargo tree --locked --offline --manifest-path "$scratch/vm-precompiled/Cargo.toml" > "$scratch/vm-tree"
if grep -qi 'boa_parser' "$scratch/vm-tree"; then
    echo 'Precompiled --vm unexpectedly depended on boa_parser' >&2
    exit 1
fi
"$shipment" build --vm "$scratch/runtime.js" -o "$scratch/vm-precompiled-bin" | grep -F 'direct Rust compilation + FerricVM'
"$scratch/vm-precompiled-bin" > "$scratch/vm-precompiled.out"
cmp "$scratch/direct.out" "$scratch/vm-precompiled.out"

cat > "$scratch/vm-delete.js" <<'JS'
const target = {first: 1, second: 2};
const remove = function* (object, key) {
    yield delete object.first;
    return delete object[key];
};
const steps = remove(target, "second");
console.log(steps.next().value);
console.log(steps.next().value);
console.log(Object.keys(target).length);
JS
"$shipment" build --vm "$scratch/vm-delete.js" -o "$scratch/vm-delete" | grep -F 'direct Rust compilation + FerricVM'
PATH= "$scratch/vm-delete" > "$scratch/vm-delete.out"
node "$scratch/vm-delete.js" > "$scratch/vm-delete.reference"
cmp "$scratch/vm-delete.reference" "$scratch/vm-delete.out"

# Post-build runtime import() with static import inside the loaded module + Async/GeneratorFunction
mkdir -p "$scratch/modtest"
cat > "$scratch/modtest/entry.mjs" <<'JS'
const suffix = "plugin";
const mod = await import("./" + suffix + ".mjs");
console.log(mod.answer);
console.log(mod.greet("Ferric"));
const g = new GeneratorFunction("a", "yield a + 1; yield a + 2;");
console.log(g(10).next().value);
const af = new AsyncFunction("x", "return await Promise.resolve(x * 2);");
console.log(await af(21));
JS
"$shipment" build "$scratch/modtest/entry.mjs" -o "$scratch/modtest/app" | grep -F 'direct Rust compilation + FerricVM'
cat > "$scratch/modtest/helper.mjs" <<'JS'
export const base = 40;
JS
cat > "$scratch/modtest/plugin.mjs" <<'JS'
import { base } from "./helper.mjs";
export const answer = base + 2;
export function greet(name) { return "hi " + name; }
JS
"$scratch/modtest/app" > "$scratch/modtest/app.out"
printf '42\nhi Ferric\n11\n42\n' > "$scratch/modtest/expected.out"
cmp "$scratch/modtest/expected.out" "$scratch/modtest/app.out"
