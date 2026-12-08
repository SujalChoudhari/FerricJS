#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR=$(dirname "$shipment")/..
export CARGO_NET_OFFLINE=true

"$shipment" build --embedded examples/cli/summary.mjs -o "$scratch/csv-summary"
expected='{"columns":["name","age"],"rows":2}'
[[ $("$scratch/csv-summary" examples/cli/people.csv) == "$expected" ]]
[[ $(cat examples/cli/people.csv | "$scratch/csv-summary") == "$expected" ]]
if "$scratch/csv-summary" "$scratch/missing.csv" >"$scratch/output" 2>"$scratch/error"; then
    echo "accepted a missing CSV file" >&2
    exit 1
fi
[[ ! -s "$scratch/output" ]]
grep -F "missing.csv" "$scratch/error"
if printf 'name,age\nAda\n' | "$scratch/csv-summary" >"$scratch/output" 2>"$scratch/error"; then
    echo "accepted a malformed CSV record" >&2
    exit 1
fi
[[ ! -s "$scratch/output" ]]
grep -F 'csv-summary:' "$scratch/error"
if printf 'name,age\n"Ada,36\n' | "$scratch/csv-summary" >"$scratch/output" 2>"$scratch/error"; then
    echo "accepted an unterminated quoted field" >&2
    exit 1
fi
grep -F 'unterminated quoted CSV field' "$scratch/error"

cat >"$scratch/io.mjs" <<'JS'
import { args, exit } from "ferric:cli";
import { readText, writeText } from "ferric:fs";
const [file] = args();
writeText(file, "FerricJS ✓");
if (readText(file) !== "FerricJS ✓") throw new Error("round-trip failed");
exit(7);
throw new Error("exit returned");
JS
"$shipment" build --embedded "$scratch/io.mjs" -o "$scratch/io"
status=0
"$scratch/io" "$scratch/written.txt" || status=$?
[[ $status == 7 ]]
[[ $(cat "$scratch/written.txt") == 'FerricJS ✓' ]]

cp -r examples/native "$scratch/native"
"$shipment" check "$scratch/native/report.mjs"
"$shipment" emit-rust --embedded "$scratch/native/report.mjs" -o "$scratch/emitted"
grep -F 'export function reverse(arg1: Uint8Array): Uint8Array;' "$scratch/emitted/ferric-native.d.ts"
"$shipment" build --embedded "$scratch/native/report.mjs" -o "$scratch/stats"

printf 'import { ratio } from "rust:my_stats"; ratio("x", 1);\n' > "$scratch/native/type.mjs"
"$shipment" build --embedded "$scratch/native/type.mjs" -o "$scratch/type-error"
if "$scratch/type-error" >"$scratch/output" 2>"$scratch/error"; then
    echo "accepted the wrong native argument type" >&2
    exit 1
fi
grep -F 'expected number' "$scratch/error"

printf 'import { missing } from "rust:my_stats";\n' > "$scratch/native/missing.mjs"
if "$shipment" check "$scratch/native/missing.mjs" 2>"$scratch/error"; then
    echo "accepted a missing JS export" >&2
    exit 1
fi
grep -F 'missing' "$scratch/error"
printf 'import "rust:unknown";\n' > "$scratch/native/missing.mjs"
if "$shipment" check "$scratch/native/missing.mjs" 2>"$scratch/error"; then
    echo "accepted an unknown Rust module" >&2
    exit 1
fi
grep -F 'unavailable standalone import "rust:unknown"' "$scratch/error"

sed -i 's/pub fn ratio/pub fn not_ratio/' "$scratch/native/my-stats/src/lib.rs"
if "$shipment" check "$scratch/native/report.mjs" 2>"$scratch/error"; then
    echo "accepted a missing Rust implementation" >&2
    exit 1
fi
grep -F 'cannot find function' "$scratch/error"

rm -r "$scratch/native"
printf '%s\n' '{"ratio":3,"label":"verified: true","positive":true,"bytes":[7,2,1],"original":[99,1,2,3,88]}' 'division by zero' >"$scratch/expected"
"$scratch/stats" >"$scratch/output"
cmp "$scratch/expected" "$scratch/output"
