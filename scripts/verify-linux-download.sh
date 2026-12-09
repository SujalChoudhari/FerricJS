#!/usr/bin/env bash
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
archive=$(realpath "${1:?pass the release archive}")
checksum=$(realpath "${2:?pass the SHA-256 checksum file}")
archive_name=$(basename "$archive")
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cp "$archive" "$scratch/"
(
    cd "$scratch"
    sha256sum --check --strict "$checksum"
)
tar -C "$scratch" -xzf "$scratch/$archive_name" shipment
mkdir "$scratch/home"
sysroot=$(rustc --print sysroot)
image=$(docker build --quiet --network host -f "$root/scripts/linux-preview.Dockerfile" "$root/scripts")
docker run --rm --network host --platform linux/amd64 \
    --user "$(id -u):$(id -g)" \
    --mount "type=bind,source=$sysroot,target=/opt/rust,readonly" \
    --mount "type=bind,source=$root/examples,target=/examples,readonly" \
    --mount "type=bind,source=$scratch,target=/work" \
    -e HOME=/work/home -e CARGO_HOME=/work/home/.cargo \
    -w /work "$image" sh -eu -c '
        export PATH="/opt/rust/bin:$PATH"
        shipment=/work/shipment
        "$shipment" --version
        "$shipment" build /examples/aot/numbers.js
        "$shipment" build --embedded /examples/modules/main.mjs
    '
bash "$root/tests/preview.sh" "$scratch/numbers" "$scratch/main"
