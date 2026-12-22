#!/usr/bin/env bash
set -euo pipefail

shipment=$(realpath "${1:-target/debug/shipment}")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$(dirname "$shipment")/..}"
source=examples/cli/jsonl
cp -R "$source" "$scratch/source"
"$shipment" build --aot-only "$scratch/source/main.mjs" -o "$scratch/jsonl-summary"
rm "$scratch/source/"*.mjs "$scratch/source/events.jsonl"
rmdir "$scratch/source"
cp "$source/events.jsonl" "$scratch/events.jsonl"

expected='{"records":3,"matched":2}'
[[ $(node "$source/reference.mjs" --field city "$scratch/events.jsonl") == "$expected" ]]
[[ $(PATH= "$scratch/jsonl-summary" --field city "$scratch/events.jsonl") == "$expected" ]]
[[ $(PATH= "$scratch/jsonl-summary" --field city - < "$scratch/events.jsonl") == "$expected" ]]

printf '{"city":"Northgate"}\ninvalid\n' > "$scratch/broken.jsonl"
status=0
PATH= "$scratch/jsonl-summary" "$scratch/broken.jsonl" >"$scratch/out" 2>"$scratch/err" || status=$?
[[ $status == 1 && ! -s "$scratch/out" ]]
grep -Fx 'jsonl-summary: line 2: malformed JSON' "$scratch/err"

if [[ ${FERRIC_TEST_DOCKER:-0} == 1 ]]; then
    docker run --rm --network none \
        --mount "type=bind,source=$scratch/jsonl-summary,target=/jsonl-summary,readonly" \
        --mount "type=bind,source=$scratch/events.jsonl,target=/events.jsonl,readonly" \
        ubuntu:24.04 /bin/sh -eu -c '
            for tool in node cargo rustc; do
                if command -v "$tool"; then exit 1; fi
            done
            /jsonl-summary --field city /events.jsonl
        ' > "$scratch/container.out"
    grep -Fx "$expected" "$scratch/container.out"
fi
