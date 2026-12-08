#!/usr/bin/env bash
set -euo pipefail

shipment=${1:-target/debug/shipment}
if [[ $(node --version) != v24.21.0 ]]; then
    echo "Run the conformance comparison with Node.js v24.21.0." >&2
    exit 1
fi

compare() {
    local path=$1 goal=$2 expected_node=$3 expected_boa=$4 input_type=commonjs
    local node_status=0 boa_status=0
    if [[ $goal == module ]]; then input_type=module; fi
    node --check --input-type="$input_type" < "$path" >/dev/null 2>&1 || node_status=$?
    "$shipment" check --source-type "$goal" "$path" >/dev/null 2>&1 || boa_status=$?
    if [[ $node_status != "$expected_node" || $boa_status != "$expected_boa" ]]; then
        echo "$path ($goal): Node status $node_status, shipment status $boa_status" >&2
        exit 1
    fi
}

compare examples/conformance/legacy.js script 0 1
compare examples/conformance/legacy.js module 1 1
compare examples/conformance/html-comment.js script 0 1
compare examples/conformance/html-comment.js module 1 1
compare examples/conformance/strict.js script 0 0
compare examples/conformance/module.mjs module 0 0
compare examples/conformance/module.mjs script 1 1

if [[ -n ${TEST262_ROOT:-} ]]; then
    compare "$TEST262_ROOT/test/language/statements/if/S12.5_A1.1_T1.js" script 0 0
fi
