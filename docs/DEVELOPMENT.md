# FerricJS architecture and performance

## Compiler pipeline

| Stage | Source | Responsibility |
| --- | --- | --- |
| CLI and validation | [main.rs](../src/main.rs), [lib.rs](../src/lib.rs), [early_errors.rs](../src/early_errors.rs) | Read sources, select the parse goal, validate syntax, and choose the execution path. |
| Module linking | [packaging.rs](../src/packaging.rs), [module_aot](../src/module_aot/) | Collect the local source graph and emit native module bindings and evaluation order. |
| Rust generation | [aot.rs](../src/aot.rs), [dynamic_aot](../src/dynamic_aot/), [aot_inference](../src/aot_inference/) | Lower the JavaScript syntax tree and specialize proven numeric, Boolean, and array operations. |
| Project output | [project_writer.rs](../src/project_writer.rs), [templates](../templates/) | Write the generated Cargo project, invoke Cargo, and select the executable artifact. |
| Native runtime | [runtime](../templates/aot/runtime/), [ferric_vm](../templates/aot/ferric_vm/), [gc.rs](../templates/aot/gc.rs) | Represent JavaScript values and bindings, implement built-ins, collect cycles, and execute hybrid bytecode. |
| Embedded runtime | [launcher.rs](../templates/launcher.rs), [host.rs](../src/host.rs), [host_event_loop.rs](../src/host_event_loop.rs), [native_config.rs](../src/native_config.rs) | Run JavaScript in Boa and expose host APIs and configured Rust crate bindings. |

Use `shipment emit-rust input.js -o generated` to trace the generated code in `generated/src/main.rs`. Compare it with `--no-type-specialization` for a view of general native lowering.

## Native representations

Proven numerical locals can use Rust scalar types. Non-escaping numeric arrays can use native vectors, and shared arrays can use packed storage with a general representation for mixed elements. Other values use [Value](../templates/aot/runtime/value/mod.rs), whose heap handles preserve object identity and shared references. JavaScript strings retain UTF-16 code units. Runtime method lookup preserves JavaScript receivers and overrides for ordinary array calls.

## Historical benchmarks

The numbers below come from earlier compiler snapshots and specific workloads. End-to-end timings include process startup. Solver-only timings measure the workload inside the process. See [the runtime comparison](../benchmarks/RUNTIME-COMPARISON.md) for methodology and raw fixtures.

Platform: Linux x86-64 (`glibc 2.39`, `AMD EPYC 9354P`), `rustc 1.98.1`, `Node v24.21.0`. All solvers run the exact same JavaScript source.

### Regression Baselines (`benchmarks/type_specialization.py`, 3-run median)

| Workload | n | Earlier typed ms | Later typed ms | General ms | Node v24.21.0 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Burst Balloons CLI | 96 | 29.39 | **16.93** | 46.85 | 47.63 |
| Shortest Route CLI | 9 | 237.17 | **19.54** | 223.94 | 59.40 |
| Shortest Route search only | 9 | 202.14 | **16.46** | 229.39 | 15.98 |
| Shortest Route search only | 8 | - | **1.66** | 25.70 | 2.48 |

### 30-Problem Algorithmic & DP Suite (`benchmarks/suite30/`, 5-run median)

- **30/30 faster than Node on CLI**; **28/30 faster than Node on solver-only** ([results_final.json](../benchmarks/suite30/results_final.json)):
  - **Headless Game of Life (`sim-life`)**: **13.35 ms** vs **15.37 ms** Node (`1.15×` solver-only; **15.71 ms vs 63.07 ms** = `4.01×` CLI).
  - **DP highlights**: `dp-egg-drop` `34.21×`, `dp-palindrome-part` `23.86×`, `dp-matrix-chain` `5.76×`, `dp-coin-change` `5.05×`, `dp-lcs` `4.15×`, `dp-lis` `3.41×`, `dp-wildcard` `3.23×`, `dp-rod-cutting` `2.31×`, `dp-knapsack` `2.15×`, `dp-tsp` `1.67×`, `dp-edit-dist` `1.19×`, `dp-subset-sum` `1.14×`.
  - **Graph / Number Theory / String / Search highlights**: `num-gcd-sum` `16.95×`, `graph-bellman` `6.95×`, `num-matpow` `6.79×`, `num-sieve` `5.19×`, `graph-scc` `4.99×`, `str-rabin-karp` `4.88×`, `graph-kruskal` `4.31×`, `graph-topo-dag` `3.56×`, `geom-convex-hull` `2.93×`, `str-anagram-groups` `2.76×`, `graph-floyd` `1.98×`, `graph-dijkstra` `1.77×`, `search-nqueens` `1.50×`, `str-z-algo` `1.36×`, `str-kmp` `1.32×`.
  - Remaining 2 within ~1 ms of Node on solver-only: `num-modexp` (`6.58 vs 6.02 ms`, `0.92×`), `search-sudoku` (`21.89 vs 21.22 ms`, `0.97×`).

### 15 Advent of Code Workloads (`benchmarks/aoc/`, 3-run median)

- **15/15 faster** in `typed` than `--no-type-specialization` (up to **10.35×** on `2022-24` and **7.41×** on `2022-17`).
- **11/15 faster than Node on CLI**; **7/15 faster on solver-only** (highlights: `2024-21` `5.36×`, `2022-17` `3.82×`, `2021-19` `1.77×`, `2023-25` `1.73×`, `2015-22` `1.37×`, `2024-24` `1.32×`, `2020-20` `1.01×`).
- Full tables and reproduction commands are in [AOC-BENCHMARK.md](../benchmarks/AOC-BENCHMARK.md).

---

### Hybrid AOT + `FerricVM` Benchmarks (vs. Bun 1.4.5 & Node v24.21.0)

Static compute stays compiled to native Rust AOT while `eval` / `new Function(...)` execute in `FerricVM` directly on `runtime::Value` and `runtime::Binding`:

| Workload | FerricJS Size | FerricJS Time | FerricJS RSS | Bun 1.4.5 Time (RSS) | Node v24.21.0 Time (RSS) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Pure AOT startup (`console.log(42)`) | **0.35 MiB** | **1.40 ms** | **2.00 MiB** | 11.74 ms (21.75 MiB) | 43.26 ms (43.12 MiB) |
| `FerricVM` startup (`new Function`) | **2.28 MiB** | **2.34 ms** | **4.12 MiB** | 11.39 ms (22.25 MiB) | 41.55 ms (43.18 MiB) |
| Hybrid AOT+VM compute (`20M` iter + `new Function` rule) | **2.31 MiB** | **71.17 ms** | **4.25 MiB** | 86.62 ms (30.38 MiB) | 123.12 ms (50.80 MiB) |
| Dynamic `eval` + `500k` `Function` calls (cached) | **2.32 MiB** | 192.58 ms | **4.12 MiB** | 18.11 ms (31.38 MiB) | 60.06 ms (52.30 MiB) |
| Dynamic `eval` + `500k` `Function` calls (3k uncached) | **2.32 MiB** | 200.77 ms | **5.50 MiB** | 31.71 ms (36.38 MiB) | 70.24 ms (54.55 MiB) |

*(Note: When `eval` is not in the same lexical scope as a hot loop, `FerricJS` keeps `specialize = true` for static functions — e.g., Hybrid AOT+VM compute beats both Bun and Node while using **7×–12× less RSS**.)*

---

## Running tests and benchmarks

```sh
cargo test --locked
cargo build --locked --bin shipment
bash tests/reference.sh
bash tests/aot.sh
bash tests/packaging.sh
bash tests/inference.sh
python3 benchmarks/type_specialization.py --repetitions 3
python3 benchmarks/aoc/run_suite.py --repetitions 3 --json-out benchmarks/aoc/results_ab.json
python3 benchmarks/aoc/run_suite.py --manifest benchmarks/suite30/manifest.json --solvers-dir benchmarks/suite30/solvers --repetitions 5 --skip-general --json-out benchmarks/suite30/results_final.json
```
