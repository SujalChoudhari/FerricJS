#!/usr/bin/env bash
set -euo pipefail

scratch=$(mktemp -d)
container=
cleanup() {
    if [[ -n $container ]]; then docker rm -f "$container" >/dev/null; fi
    rm -rf "$scratch"
}
trap cleanup EXIT
if [[ $# == 2 ]]; then
    direct=$(realpath "$1")
    embedded=$(realpath "$2")
else
    shipment=$(realpath "${1:-target/debug/shipment}")
    export CARGO_TARGET_DIR=$(dirname "$shipment")/..
    direct="$scratch/numbers"
    embedded="$scratch/main"
    (
        sample_source="$PWD/examples"
        cd "$scratch"
        "$shipment" build "$sample_source/aot/numbers.js"
        "$shipment" build --embedded "$sample_source/modules/main.mjs"
    )
fi
container=$(docker create --network none ubuntu:24.04 /bin/sh -eu -c '
    for tool in node rustc cargo; do
        if command -v "$tool"; then exit 1; fi
    done
    /direct > /tmp/direct-out
    printf "2\n3\n7\nNaN\nInfinity\n-0\n" | cmp - /tmp/direct-out
    /runtime > /tmp/runtime-out 2>/tmp/runtime-err
    printf "counter initialized\nlive binding: 2\npromise: 2\n" | cmp - /tmp/runtime-out
    printf "diagnostic: example\n" | cmp - /tmp/runtime-err
    ldd --version | head -n 1
')
docker cp "$direct" "$container:/direct"
docker cp "$embedded" "$container:/runtime"
docker start --attach "$container"
[[ $(docker inspect --format "{{.State.ExitCode}}" "$container") == 0 ]]
