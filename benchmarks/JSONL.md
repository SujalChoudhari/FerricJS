# JSON Lines CLI benchmark

This benchmark exercises the [JSON Lines showcase](../examples/cli/jsonl/README.md)
with the same command and record-processing modules in every runtime. Node
uses a JavaScript host adapter and FerricJS uses the AOT host modules. The
optional Bun and Deno executables compile the Node-compatible entry.

```sh
cargo build --locked --bin shipment
python3 benchmarks/jsonl_cli.py --shipment target/debug/shipment \
    --bun /path/to/bun --deno /path/to/deno --json-out /tmp/ferricjs-jsonl.json
```

Timings use fresh processes and include startup, file I/O, parsing, filtering,
and output. The tiny fixture has three records and the large fixture has
50,000. The benchmark checks every output against the deterministic fixture
counts and records median and range over seven samples by default. Peak RSS
is measured in a separate run using GNU `time`. Build time and executable
size are reported separately. Node runs in script mode, so there is no
corresponding standalone build size.
