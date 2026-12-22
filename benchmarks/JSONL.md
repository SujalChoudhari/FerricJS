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

## Recorded run

The Linux x86-64 host used glibc 2.39, an AMD EPYC 9354P, and Rust 1.98.1.
All four executions agreed with the expected output for all seven samples
per workload. FerricJS was built from the integration compiler at
`b88895a`. Other verification builds shared the host during this run, so
build times and close execution timings can vary. The [raw report](jsonl-results.json)
includes input sizes, sample ranges, and the compiler checksum.

| Execution | Tiny median | Large median | Large throughput | Large peak RSS | Build time | Executable |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| FerricJS strict AOT | 4.71 ms | 282.32 ms | 3.51 MiB/s | 14.40 MiB | 81.94 s | 4.54 MiB |
| Node 24.21.0 script | 59.38 ms | 111.65 ms | 8.87 MiB/s | 60.18 MiB | — | — |
| Bun 1.4.5 standalone | 19.65 ms | 73.85 ms | 13.42 MiB/s | 39.12 MiB | 1.10 s | 104.15 MiB |
| Deno 2.9.6 standalone | 70.85 ms | 183.13 ms | 5.41 MiB/s | 55.05 MiB | 1.50 s | 99.50 MiB |

FerricJS took the least time on the tiny input and used the least peak
memory on the large input. Bun processed the large input fastest.
