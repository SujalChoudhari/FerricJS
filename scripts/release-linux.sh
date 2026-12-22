#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
output=$(realpath -m "${1:-target/release-preview}")
toolchain=1.98.1
if [[ $(uname -sm) != 'Linux x86_64' ]] ||
   [[ $(lsb_release -is) != Ubuntu || $(lsb_release -rs) != 24.04 ]] ||
   [[ $(getconf GNU_LIBC_VERSION) != 'glibc 2.39' ]]; then
    echo 'Build this release on Ubuntu 24.04 x86-64 with glibc 2.39.' >&2
    exit 1
fi
if [[ $(rustc --version) != "rustc $toolchain "* ||
      $(cargo --version) != "cargo $toolchain "* ]]; then
    echo "Build this release with Rust and Cargo $toolchain." >&2
    exit 1
fi

export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-"$(pwd)/target"}
export CARGO_TARGET_DIR=$(realpath -m "$CARGO_TARGET_DIR")
cargo test --locked
cargo build --locked --release --bin shipment
shipment="$CARGO_TARGET_DIR/release/shipment"
export FERRIC_TEST_DOCKER=1
for check in reference aot inference direct-conformance native-modules packaging standalone-host native-host jsonl-showcase preview; do
    bash "tests/$check.sh" "$shipment"
done

read -r command version extra < <("$shipment" --version)
if [[ $command != shipment || ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+([-+][a-zA-Z0-9.+-]+)?$ || -n $extra ]]; then
    echo 'shipment did not report a valid release version.' >&2
    exit 1
fi
base="shipment-$version-x86_64-unknown-linux-gnu"
mkdir -p "$output"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
install -m 755 "$shipment" "$scratch/shipment"
tar --sort=name --mtime='@0' --owner=0 --group=0 --numeric-owner \
    -C "$scratch" -czf "$scratch/$base.tar.gz" shipment
(
    cd "$scratch"
    sha256sum "$base.tar.gz" > "$base.tar.gz.sha256"
)
bash scripts/verify-linux-download.sh "$scratch/$base.tar.gz" "$scratch/$base.tar.gz.sha256"
install -m 644 "$scratch/$base.tar.gz" "$scratch/$base.tar.gz.sha256" "$output/"
printf 'Verified archive and checksum in %s\n' "$output"
