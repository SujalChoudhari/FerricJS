#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(dirname "$shipment")/..}"
export CARGO_NET_OFFLINE=true

cat >"$scratch/host-wrapper.mjs" <<'JS'
export { args as cliArgs, exit, readStdin, writeStderr, writeStdout } from "ferric:cli";
export * as fsNs from "ferric:fs";
export * from "ferric:fs";
JS

cat >"$scratch/host-check.mjs" <<'JS'
import * as cli from "ferric:cli";
import { args, exit, readStdin, writeStderr, writeStdout } from "ferric:cli";
import * as fs from "ferric:fs";
import { readText, writeText } from "ferric:fs";
import { cliArgs, fsNs, readText as reExportedReadText } from "./host-wrapper.mjs";

function assert(cond, msg) {
    if (!cond) throw new Error(msg);
}

function assertThrows(fn, ErrorType, msg) {
    let threw = false;
    try {
        fn();
    } catch (e) {
        threw = true;
        assert(e instanceof ErrorType, `${msg}: expected ${ErrorType.name}, got ${e && e.name}: ${e}`);
    }
    assert(threw, `${msg}: did not throw`);
}

// Namespace, live binding, and re-export identity
assert(cliArgs === args && cliArgs === cli.args, "cliArgs identity");
assert(reExportedReadText === readText && reExportedReadText === fs.readText, "readText identity");
assert(fsNs === fs, "re-exported namespace identity");
assert(Object.isExtensible(cli) === false, "namespace not extensible");
assertThrows(() => { cli.args = 1; }, TypeError, "namespace immutable");
assert(Object.keys(cli).sort().join(",") === "args,exit,readStdin,writeStderr,writeStdout", "cli keys");
assert(Object.keys(fs).sort().join(",") === "readText,writeText", "fs keys");

const dynCli = await import("ferric:cli");
const fsSpec = "ferric:" + "fs";
const dynFs = await import(fsSpec);
assert(dynCli === cli, "dynamic cli namespace identity");
assert(dynFs === fs, "computed dynamic fs namespace identity");

// Arity and strict type errors
assertThrows(() => args(1), TypeError, "args arity");
assertThrows(() => readStdin(1), TypeError, "readStdin arity");
assertThrows(() => writeStdout(), TypeError, "writeStdout arity 0");
assertThrows(() => writeStdout("a", "b"), TypeError, "writeStdout arity 2");
assertThrows(() => writeStderr(), TypeError, "writeStderr arity 0");
assertThrows(() => exit(), TypeError, "exit arity 0");
assertThrows(() => readText(), TypeError, "readText arity 0");
assertThrows(() => writeText("a"), TypeError, "writeText arity 1");
assertThrows(() => writeText("a", "b", "c"), TypeError, "writeText arity 3");

assertThrows(() => writeStdout(123), TypeError, "writeStdout number");
assertThrows(() => writeStderr(null), TypeError, "writeStderr null");
assertThrows(() => readText({ toString() { return "x"; } }), TypeError, "readText object coercion");
assertThrows(() => writeText("x", 42), TypeError, "writeText number");
assertThrows(() => writeStdout("\uD800"), TypeError, "writeStdout lone surrogate");
assertThrows(() => writeText("x", "\uD800"), TypeError, "writeText lone surrogate");
assertThrows(() => exit("0"), TypeError, "exit string");
assertThrows(() => exit(true), TypeError, "exit boolean");
assertThrows(() => exit(1n), TypeError, "exit bigint");
assertThrows(() => exit(-1), RangeError, "exit negative");
assertThrows(() => exit(256), RangeError, "exit >255");
assertThrows(() => exit(1.5), RangeError, "exit non-integer");
assertThrows(() => exit(NaN), RangeError, "exit NaN");
assertThrows(() => exit(Infinity), RangeError, "exit Infinity");
assertThrows(() => new args(), TypeError, "args construct");
assertThrows(() => new readText("x"), TypeError, "readText construct");

// CLI + FS round-trip
const [outFile, tag] = args();
const stdinText = readStdin();
writeText(outFile, `${tag}:${stdinText}`);
const roundTrip = readText(outFile);
assert(roundTrip === `${tag}:${stdinText}`, "fs round-trip");
assertThrows(() => readText(`${outFile}.missing`), Error, "missing file Error");
assertThrows(() => readText("invalid-utf8"), Error, "invalid UTF-8");
assertThrows(() => writeText(".", "text"), Error, "write to directory");
try {
    readText(`${outFile}.missing`);
} catch (e) {
    assert(String(e.message).includes(`${outFile}.missing`), "missing file path in error");
}

writeStdout(`out:${roundTrip}`);
writeStderr(`err:${tag}`);
exit(7);
throw new Error("exit returned");
JS

# 1. check command
"$shipment" check "$scratch/host-check.mjs"

printf 'import { missing } from "ferric:cli";\n' >"$scratch/bad-export.mjs"
if "$shipment" check "$scratch/bad-export.mjs" 2>"$scratch/err"; then
    echo "accepted missing export from ferric:cli" >&2
    exit 1
fi
grep -F 'missing' "$scratch/err"

printf 'import "ferric:unknown";\n' >"$scratch/bad-mod.mjs"
if "$shipment" check "$scratch/bad-mod.mjs" 2>"$scratch/err"; then
    echo "accepted unknown ferric module" >&2
    exit 1
fi
grep -F 'unavailable standalone import "ferric:unknown"' "$scratch/err"

printf 'import { parse } from "ferric:csv";\n' >"$scratch/csv-only.mjs"
if "$shipment" build --aot-only "$scratch/csv-only.mjs" -o "$scratch/csv-bin" 2>"$scratch/err"; then
    echo "accepted ferric:csv in --aot-only" >&2
    exit 1
fi
grep -F 'direct compilation unavailable' "$scratch/err"

# 2. emit-rust --aot-only: no Boa, no FerricVM
"$shipment" emit-rust --aot-only "$scratch/host-check.mjs" -o "$scratch/emitted" |
    grep -Fx "Created $scratch/emitted (direct Rust compilation)"
cargo tree --locked --offline --manifest-path "$scratch/emitted/Cargo.toml" >"$scratch/tree"
if grep -qi boa "$scratch/tree"; then
    echo "AOT host project unexpectedly depends on Boa" >&2
    exit 1
fi
if [[ -e "$scratch/emitted/src/ferric_vm" || -f "$scratch/emitted/src/ferric_vm.rs" ]]; then
    echo "AOT host project unexpectedly emitted ferric_vm.rs" >&2
    exit 1
fi

# 3. Direct --aot-only vs --embedded parity on module graph
"$shipment" build --aot-only "$scratch/host-check.mjs" -o "$scratch/host-aot" |
    grep -Fx "Built $scratch/host-aot (direct Rust compilation)"
"$shipment" build --embedded "$scratch/host-check.mjs" -o "$scratch/host-emb" |
    grep -Fx "Built $scratch/host-emb (embedded Boa runtime)"

run_and_verify() {
    local bin="$1"
    local file="$2"
    local status=0
    (cd "$scratch" && printf 'hello ✓' | "$bin" "${file##*/}" 'tag-1') >"$scratch/stdout" 2>"$scratch/stderr" || status=$?
    [[ "$status" -eq 7 ]]
    [[ "$(cat "$file")" == 'tag-1:hello ✓' ]]
    [[ "$(cat "$scratch/stdout")" == 'out:tag-1:hello ✓' ]]
    [[ "$(cat "$scratch/stderr")" == 'err:tag-1' ]]
}

printf '\377' > "$scratch/invalid-utf8"
run_and_verify "$scratch/host-aot" "$scratch/aot.txt"
run_and_verify "$scratch/host-emb" "$scratch/emb.txt"

# 4. Script (.js) dynamic import parity (direct --aot-only vs --embedded)
cat >"$scratch/script-host.js" <<'JS'
Promise.all([import("ferric:cli"), import("ferric:" + "fs")]).then(([cli, fs]) => {
    const [file] = cli.args();
    fs.writeText(file, "script-ok");
    cli.writeStdout(fs.readText(file));
    cli.exit(3);
});
JS

"$shipment" check "$scratch/script-host.js"
"$shipment" build --aot-only "$scratch/script-host.js" -o "$scratch/script-aot" |
    grep -Fx "Built $scratch/script-aot (direct Rust compilation)"
"$shipment" build --embedded "$scratch/script-host.js" -o "$scratch/script-emb" |
    grep -Fx "Built $scratch/script-emb (embedded Boa runtime)"

for pair in "$scratch/script-aot:$scratch/s-aot.txt" "$scratch/script-emb:$scratch/s-emb.txt"; do
    bin="${pair%%:*}"
    file="${pair#*:}"
    status=0
    "$bin" "$file" >"$scratch/stdout" 2>"$scratch/stderr" || status=$?
    [[ "$status" -eq 3 ]]
    [[ "$(cat "$file")" == 'script-ok' ]]
    [[ "$(cat "$scratch/stdout")" == 'script-ok' ]]
    [[ ! -s "$scratch/stderr" ]]
done
