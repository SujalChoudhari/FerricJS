# Native algorithm benchmark

Run `cargo build --locked --bin shipment`, then run `python3 benchmarks/native_algorithms.py --deployment` from the repository root. The script builds both programs with Cargo's release profile. It checks the emitted dependency trees, validates outputs against Node and brute-force oracles, and deploys only the native binaries to an offline Ubuntu 24.04 container. Omit `--deployment` to run without Docker.

The LeetCode solution uses interval dynamic programming with O(n³) time and O(n²) space. The Advent of Code solution visits the permutation search tree using an active prefix of available cities. The distance is accumulated during traversal, so the total number of branch steps is O(n!), with linear recursion depth and a quadratic distance table. The benchmark uses deterministic synthetic inputs.

## Recorded run

Ubuntu 24.04 x86-64, glibc 2.39, Linux 6.8.0-147-generic, AMD EPYC 9354P. Rust 1.98.1, Cargo 1.98.1, Node.js 24.21.0. Both executables were built with Cargo `--release`. Wall-clock build times with the existing Cargo cache were **1,877.84 ms** for Burst Balloons and **996.55 ms** for Shortest Route.

The execution figures are medians of five runs per input. They include process startup, reading and parsing stdin, the algorithm, and writing stdout. Compilation is excluded.

| Workload | n | Native ms | Node ms | Result |
| --- | ---: | ---: | ---: | ---: |
| Burst Balloons | 32 | 4.28 | 46.18 | 11152 |
| Burst Balloons | 64 | 17.06 | 51.06 | 25019 |
| Burst Balloons | 96 | 49.04 | 52.64 | 38332 |
| Shortest Route | 6 | 2.45 | 44.30 | 56 |
| Shortest Route | 8 | 35.89 | 52.05 | 54 |
| Shortest Route | 9 | 283.15 | 62.55 | 55 |

At nine cities, the compiled route solver was slower than Node on this run. The smaller trials include a larger proportion of process startup time.
