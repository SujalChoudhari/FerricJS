# FerricJS Native Benchmark Suite (15 AoC + 30 Algorithmic Workloads)

This report documents the 15-problem Advent of Code benchmark suite (`benchmarks/aoc/`) and the 30-problem algorithmic/DP suite (`benchmarks/suite30/`), alongside the Shortest Route and Burst Balloons regression baselines (`benchmarks/type_specialization.py`).

See the [cross-runtime follow-up](RUNTIME-COMPARISON.md) for Bun and Deno, independent answer checks, and corrections to the maze solver and jigsaw fixtures. The tables below record the original run.

## Environment & Reproduction

- **Target**: x86-64 Linux (`glibc 2.39`, `AMD EPYC 9354P 32-Core Processor`)
- **Toolchain**: `rustc 1.98.1`, `cargo 1.98.1`, `Node v24.21.0`
- **Build mode**: `shipment build --release` (direct Rust compilation, verified via `cargo tree` to have zero `boa` dependency)

Run locally from the repository root without GitHub Actions:

```sh
cargo test --locked
cargo build --locked --bin shipment
python3 benchmarks/type_specialization.py --repetitions 3
python3 benchmarks/aoc/generate_fixtures.py
python3 benchmarks/aoc/run_suite.py --repetitions 3 --json-out benchmarks/aoc/results_ab.json
python3 benchmarks/suite30/generate_fixtures.py
python3 benchmarks/aoc/run_suite.py --manifest benchmarks/suite30/manifest.json --solvers-dir benchmarks/suite30/solvers --repetitions 5 --skip-general --json-out benchmarks/suite30/results_final.json
```

Each solver reads its input via `readText()`, parses input before `performance.now()`, measures only the solver call, and prints the verified answer on line 1 and elapsed milliseconds on line 2. Both FerricJS and Node v24.21.0 execute the exact same JavaScript source.

## Compiler & Runtime Improvements Implemented

All optimizations were implemented as general language/compiler capabilities in `src/aot_inference.rs`, `src/dynamic_aot.rs`, `templates/aot/runtime.rs`, and `templates/aot/Cargo.toml` with zero puzzle-specific shortcuts:

1. **Integer (`Fact::Int` -> `i64`), `Fact::Boolean`, `Fact::String`, `NumberOrUndefined`, and `NumberArray`/`NumberMatrix` inference**:
   - Infers `i64` bindings/signatures for integer literals, `.length`, `.indexOf`/`.lastIndexOf`, bitwise ops, and integer arithmetic; infers `bool` return types (`JsResult<bool>`) and logical `&&`/`||` boolean expressions; infers `Fact::String` for `.trim()`, `.charAt()`, `String()`, `String.fromCharCode()`, and string `+`; infers `Fact::Number` for `.charCodeAt()`, and `Fact::NumberArray` for `NumberMatrix[idx]`.
   - Flow-sensitive `!== undefined` narrowing (`narrow_defined`), local `NumberOrUndefined -> Number` (`NaN`) narrowing when `undefined` is never observed, and tuple element facts (`return_tuple`, `parameter_tuples`).
2. **Unboxed `Vec<f64>`, `Vec<i32>`, `Vec<i64>`, `&ArrayHandle`, and Double-Buffer Swap Aliases**:
   - Non-escaping, non-aliased `NumberArray`s lower to `Vec<f64>`, `&[f64]`, and `&mut Vec<f64>` (even with `NumberOrUndefined` element writes when elements are never `=== undefined` checked); bitwise-only arrays lower to `Vec<i32>` / `&mut Vec<i32>`; `% MOD`-bounded integer DP arrays lower to `Vec<i64>`.
   - Conditional double-buffer aliases (`const cur = c ? a : b; const nxt = c ? b : a;`) lower to `let (cur, nxt): (&[f64], &mut Vec<f64>) = ...` with zero `RefCell` overhead.
   - Non-reassigned `ArrayHandle` parameters pass by `&ArrayHandle`.
3. **Zero-alloc Strings, `FxBuildHasher`, Fast Bitwise & Modulo Helpers**:
   - `JsText::Static(&'static [u16])` for string literals and `JsText::Owned(Rc<Vec<u16>>)` with `runtime::text_append_parts` (`Rc::get_mut` in-place `+=`) and small-integer fast formatting.
   - Direct `runtime::str_char_code_at`, `runtime::str_len_int`, and `runtime::str_trim` helpers bypassing `Vec<Value>` method dispatch.
   - `runtime::fmod_fast` / `fmod_fast_int` integer fast path up to `2^63`, `runtime::floor_div_const` for non-power-of-two `Math.floor(x / K)`, `runtime::to_i32` fast paths, `runtime::vec_bit_op` / `vec_i32_bit_op` single-lookup compound bitwise ops, and `codegen-units = 1` in `templates/aot/Cargo.toml`.

## Regression Baselines (Shortest Route & Burst Balloons)

| Workload | n | Before Typed ms | After Typed ms | General ms | Node v24.21.0 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Burst Balloons CLI | 96 | 29.39 | **16.93** | 46.85 | 47.63 |
| Shortest Route CLI | 9 | 237.17 | **19.54** | 223.94 | 59.40 |
| Shortest Route search only | 9 | 202.14 | **16.46** | 229.39 | 15.98 |

In `shortest-route.js`, `available` now lowers to `Vec<f64>` (`UnboxedVec`), cutting Shortest Route search-only (`n=9`) by **12.3x** (`202.14 ms -> 16.46 ms`, vs `15.98 ms` Node) and beating Node on CLI by **3.0x** (`19.54 ms` vs `59.40 ms`), while `n=8` search-only runs in `1.66 ms` vs `2.48 ms` Node.

## 15 Advent of Code Workloads (A/B & Node Comparison)

Medians of 3 stress runs (+1 warmup) per workload:

| Workload | Part | Typed Solver ms | General Solver ms | Node Solver ms | Typed vs Node | Typed CLI ms | Node CLI ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `2015-22` Wizard Simulator | 2 | **8.11** | 17.70 | 11.09 | **1.37x** | **10.20** | 54.15 |
| `2016-11` RTG | 2 | 39.71 | 58.29 | 24.18 | 0.61x | **42.16** | 80.33 |
| `2017-18` Duet | 2 | 342.29 | 358.92 | 86.24 | 0.25x | 344.79 | 136.82 |
| `2018-23` Teleportation | 2 | 5.43 | 24.55 | 2.52 | 0.46x | **7.54** | 47.19 |
| `2019-18` Many-Worlds | 2 | 2095.20 | 3807.76 | 1304.01 | 0.62x | 2112.18 | 1375.79 |
| `2020-20` Jurassic Jigsaw | 2 | **4.48** | 11.96 | 4.54 | **1.01x** | **6.00** | 53.02 |
| `2021-19` Beacon Scanner | 2 | **42.24** | 58.70 | 74.84 | **1.77x** | **44.47** | 123.88 |
| `2021-23` Amphipod | 2 | 1733.56 | 3147.21 | 561.91 | 0.32x | 1737.54 | 627.19 |
| `2022-16` Volcanium | 2 | 939.93 | 2887.96 | 213.52 | 0.23x | 942.95 | 259.38 |
| `2022-17` Pyroclastic Flow | 2 | **3.17** | 23.50 | 12.11 | **3.82x** | **5.10** | 53.57 |
| `2022-24` Blizzard Basin | 2 | 45.78 | 473.77 | 29.51 | 0.64x | **48.01** | 77.28 |
| `2023-12` Hot Springs | 2 | 3.92 | 4.82 | 3.36 | 0.86x | **5.67** | 48.04 |
| `2023-25` Snowverload | 1 | **0.41** | 0.95 | 0.70 | **1.73x** | **2.14** | 43.69 |
| `2024-21` Keypad Conundrum | 2 | **0.74** | 2.86 | 3.95 | **5.36x** | **2.35** | 53.66 |
| `2024-24` Crossed Wires | 2 | **2.06** | 5.35 | 2.72 | **1.32x** | **4.17** | 52.90 |

- **7/15** faster than Node on solver-only; **11/15** faster on CLI.
- **15/15** faster in `typed` mode than `--no-type-specialization` (up to **10.35x** on `2022-24` and **7.41x** on `2022-17`).

## 30-Problem Algorithmic & DP Suite (`benchmarks/suite30/`)

Medians of 5 stress runs (+1 warmup) per workload ([results_final.json](results_final.json)):
- **28/30** faster than Node on solver-only (`dp-egg-drop` 34.21x, `dp-palindrome-part` 23.86x, `num-gcd-sum` 16.95x, `graph-bellman` 6.95x, `num-matpow` 6.79x, `dp-matrix-chain` 5.76x, `num-sieve` 5.19x, `dp-coin-change` 5.05x, `graph-scc` 4.99x, `str-rabin-karp` 4.88x, `graph-kruskal` 4.31x, `dp-lcs` 4.15x, `graph-topo-dag` 3.56x, `dp-lis` 3.41x, `dp-wildcard` 3.23x, `geom-convex-hull` 2.93x, `str-anagram-groups` 2.76x, `dp-rod-cutting` 2.31x, `dp-knapsack` 2.15x, `graph-floyd` 1.98x, `graph-dijkstra` 1.77x, `dp-tsp` 1.67x, `search-nqueens` 1.50x, `str-z-algo` 1.36x, `str-kmp` 1.32x, `dp-edit-dist` 1.19x, `sim-life` 1.15x, `dp-subset-sum` 1.14x). Only `num-modexp` (`6.58 vs 6.02 ms`, `0.92x`) and `search-sudoku` (`21.89 vs 21.22 ms`, `0.97x`) were within ~0.7 ms of Node in that 5-run median.
- **30/30** faster than Node on CLI.
