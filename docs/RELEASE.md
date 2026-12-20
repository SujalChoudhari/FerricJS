# Linux preview

`shipment` builds on Ubuntu 24.04 x86-64, using glibc 2.39, Rust and Cargo
1.98.1, and a C linker. Generated applications run on the same baseline
without the Rust toolchain, Node, or their original source files.

Download the archive and matching checksum from [GitHub Releases](https://github.com/SujalChoudhari/FerricJS/releases). Verify the archive from the directory containing both files, then extract it and place `shipment` on your `PATH`.

```sh
sha256sum --check shipment-0.1.1-x86_64-unknown-linux-gnu.tar.gz.sha256
tar -xzf shipment-0.1.1-x86_64-unknown-linux-gnu.tar.gz
install -Dm755 shipment "$HOME/.local/bin/shipment"
mkdir -p ~/.local/bin
install -m 755 shipment ~/.local/bin/shipment
```

```sh
shipment build app.js
./app
```

The output uses the entry file's stem in the working directory. An entry
without an extension gets a `.out` suffix. Use `-o` to name or relocate the
executable, and `--embedded` for programs that need the Boa compatibility mode.

## Release gate

Run the gate on the supported Ubuntu host with Node v24.21.0 and Docker.
Docker needs network access to prepare the temporary build image and fetch the
locked Cargo dependencies. The generated binaries run in a separate container
with networking disabled.

```sh
bash scripts/release-linux.sh
```

The gate runs the Rust, reference, AOT, inference, differential, packaging,
host, and deployment checks. It produces the versioned archive and its
checksum under `target/release-preview/`. It also verifies the archive,
extracts `shipment` into a clean Ubuntu build container, builds a direct
script and an embedded module, and then runs both applications offline.

To verify the actual files downloaded from GitHub, pass the archive and
checksum to the same download check.

```sh
bash scripts/verify-linux-download.sh \
  shipment-0.1.1-x86_64-unknown-linux-gnu.tar.gz \
  shipment-0.1.1-x86_64-unknown-linux-gnu.tar.gz.sha256
```
