# Compile-time type specialization benchmark

Run `cargo build --locked --bin shipment`, then `python3 benchmarks/type_specialization.py --deployment` from the repository root. Use Node 24.21.0 as the reference. Docker is needed only for `--deployment`.

Both native versions use Cargo's release profile. The general version uses `--no-type-specialization`. The script checks both versions against Node and brute-force oracles, inspects generated project dependencies, and optionally runs both sets of binaries in a clean Ubuntu 24.04 container with no source files or toolchains. For search-only timings, it gives the original recursive Shortest Route function a prebuilt matrix and measures the search call with a monotonic clock inside the process. CLI timings include startup, parsing, computation, and output.

## shipment 0.1.1

A five-run median on Linux x86-64 with glibc 2.39, AMD EPYC 9354P,
Rust 1.98.1, and Node 24.21.0. Release builds matched Node and the
brute-force oracles in both native modes. Release checks also ran on
the host during these measurements, so close timings can vary.

| Workload | n | Typed ms | General ms | Node ms | Result |
| --- | ---: | ---: | ---: | ---: | ---: |
| Burst Balloons CLI | 32 | 7.67 | 10.48 | 68.78 | 11152 |
| Burst Balloons CLI | 64 | 22.31 | 27.14 | 73.80 | 25019 |
| Burst Balloons CLI | 96 | 44.04 | 64.51 | 79.29 | 38332 |
| Shortest Route CLI | 6 | 6.39 | 7.97 | 136.49 | 56 |
| Shortest Route search only | 6 | 0.32 | 1.41 | 0.39 | 56 |
| Shortest Route CLI | 8 | 23.81 | 86.81 | 54.42 | 54 |
| Shortest Route search only | 8 | 18.94 | 134.59 | 4.76 | 54 |
| Shortest Route CLI | 9 | 180.39 | 734.04 | 62.41 | 55 |
| Shortest Route search only | 9 | 160.63 | 737.99 | 15.93 | 55 |

## Earlier recorded run

Ubuntu 24.04 x86-64, glibc 2.39, Linux 6.8.0-147-generic, AMD EPYC 9354P. Rust 1.98.1, Cargo 1.98.1, Node 24.21.0. Timings are medians of five runs per input. Build timings are wall-clock results with the existing Cargo cache.

| Program | Mode | Build ms | Bytes |
| --- | --- | ---: | ---: |
| balloons | typed | 860.54 | 573528 |
| balloons | general | 1002.50 | 582800 |
| route | typed | 873.99 | 600152 |
| route | general | 935.58 | 612952 |

| Workload | n | Typed ms | General ms | Node ms | Result |
| --- | ---: | ---: | ---: | ---: | ---: |
| Burst Balloons CLI | 32 | 3.12 | 4.22 | 45.73 | 11152 |
| Burst Balloons CLI | 64 | 9.92 | 18.00 | 44.15 | 25019 |
| Burst Balloons CLI | 96 | 28.51 | 57.52 | 48.78 | 38332 |
| Shortest Route CLI | 6 | 2.35 | 2.48 | 44.24 | 56 |
| Shortest Route search only | 6 | 0.51 | 0.69 | 0.34 | 56 |
| Shortest Route CLI | 8 | 29.00 | 39.03 | 49.93 | 54 |
| Shortest Route search only | 8 | 22.53 | 35.25 | 3.87 | 54 |
| Shortest Route CLI | 9 | 229.71 | 327.31 | 56.14 | 55 |
| Shortest Route search only | 9 | 201.25 | 332.86 | 13.52 | 55 |

At nine cities, the typed search took about 40% less time than native general lowering. Node remained faster on the search-only workload. The emitted Rust uses plain `f64` counters and typed handles for the available-city array. The accumulated route distance can still go through general numeric operations when the analysis cannot rule out an absent edge.
