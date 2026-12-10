# FerricJS Development, Optimization & Benchmarks

## 1. Repository Architecture

| Path | Role |
| --- | --- |
| [src/aot_inference.rs](file:///tmp/ferricjs-aoc/src/aot_inference.rs) | Flow- and call-graph type inference, tuple element tracking, `UnboxedVec` / `Vec<i32>` / `Vec<i64>` / conditional-alias analysis |
| [src/dynamic_aot.rs](file:///tmp/ferricjs-aoc/src/dynamic_aot.rs) | Direct JS AST -> specialized Rust codegen |
| [templates/aot/runtime.rs](file:///tmp/ferricjs-aoc/templates/aot/runtime.rs) | Native AOT runtime (`Value`, `JsText`, `ArrayHandle`, `FxBuildHasher`, unboxed `vec_*` / `str_*` / `fmod_fast` helpers) |
| [templates/aot/ferric_vm.rs](file:///root/RustScript/templates/aot/ferric_vm.rs) | Pure-Rust `FerricVM` bytecode compiler & executor over `runtime::Value` and `runtime::Binding` (zero-alloc `exec_sync_fast` path, `EvalScope`, generator/async frame suspension) |
| [templates/aot/Cargo.toml](file:///tmp/ferricjs-aoc/templates/aot/Cargo.toml) | Emitted binary Cargo manifest (`ryu-js` dependency, `codegen-units = 1` release profile) |
| [templates/aot/Cargo.vm.toml](file:///root/RustScript/templates/aot/Cargo.vm.toml) | Emitted Cargo manifest when `FerricVM` needs runtime `boa_parser` (`--features parser`, LTO + `panic = "abort"` + `strip = true`) |
| [src/host.rs](file:///tmp/ferricjs-aoc/src/host.rs) | `HostModuleLoader`, `native_module`, standalone `ferric:*` capabilities, and `HostEventLoop` (`setTimeout`, `clearTimeout`, `queueMicrotask`, `performance.now`) |
| [src/lib.rs](file:///tmp/ferricjs-aoc/src/lib.rs) | Library embedding API (`Context`, `evaluate_script`, `evaluate_module`, `run_jobs`) |
| [src/main.rs](file:///tmp/ferricjs-aoc/src/main.rs) | `shipment` CLI (`check`, `emit-rust`, `build`) |

---

## 2. Performance Optimizations Implemented

All optimizations are general-purpose compiler and runtime passes with zero workload-specific shortcuts:

1. **Type Inference & Local/Return Specialization** ([src/aot_inference.rs](file:///tmp/ferricjs-aoc/src/aot_inference.rs)):
   - Lattice facts: `Fact::Int` (`i64`), `Fact::Number` (`f64`), `Fact::NumberOrUndefined` (`Option<f64>`), `Fact::Undefined`, `Fact::Boolean` (`bool`), `Fact::String`, `Fact::NumberArray`, `Fact::NumberMatrix`.
   - Flow-sensitive `!== undefined` narrowing (`narrow_defined`).
   - Local `NumberOrUndefined -> Number` (`NaN`) narrowing (`undef_sensitive`) when `undefined` is never observed.
   - `AssignOp::Add` (`+=`) inference (`add_writes`) so numeric `+=` stays `Fact::Number` instead of widening to `Option<f64>`.
   - Cross-function tuple element tracking (`return_tuple`, `parameter_tuples`).
   - Boolean function return specialization (`JsResult<bool>`) and logical `&&`/`||` boolean inference.
   - String/char method inference (`.charCodeAt()` -> `Number`, `.indexOf()`/`.lastIndexOf()` -> `Int`, `.trim()`/`.charAt()`/`String()`/`String.fromCharCode()`/string `+` -> `String`) and `NumberMatrix[idx]` -> `NumberArray`.

2. **Unboxing & Aliasing Elimination** ([src/aot_inference.rs](file:///tmp/ferricjs-aoc/src/aot_inference.rs), [src/dynamic_aot.rs](file:///tmp/ferricjs-aoc/src/dynamic_aot.rs)):
   - **`Vec<f64>` (`UnboxedVec`)**: Non-escaping, non-aliased `NumberArray`s lower to `Vec<f64>`, `&[f64]`, and `&mut Vec<f64>` (including `NumberOrUndefined` writes/pushes when elements are never `=== undefined` checked).
   - **`Vec<i32>` (`I32MutRef`)**: Bitwise-only arrays (`fill(i32)` + `|=`/`^=`/`&=`) lower to `Vec<i32>` / `&mut Vec<i32>`, eliminating `to_i32`/`f64::from` conversions.
   - **`Vec<i64>` (`I64MutRef`)**: `% MOD`-bounded integer DP arrays lower to `Vec<i64>`, enabling native integer `+` and magic-multiply `%`.
   - **Double-buffer swap-alias unboxing**: Consecutive `const cur = c ? a : b; const nxt = c ? b : a;` declarations lower to `let (cur, nxt): (&[f64], &mut Vec<f64>) = ...` with zero `RefCell` overhead.
   - **Borrowed parameters**: Non-reassigned `ArrayHandle` parameters pass by `&ArrayHandle`; `named_call` evaluates scalar arguments before `&mut` vec borrows.

3. **Runtime & Codegen Fast Paths** ([templates/aot/runtime.rs](file:///tmp/ferricjs-aoc/templates/aot/runtime.rs), [templates/aot/Cargo.toml](file:///tmp/ferricjs-aoc/templates/aot/Cargo.toml)):
   - `JsText::Static(&'static [u16])` for zero-alloc string literals, `JsText::Owned(Rc<Vec<u16>>)` with `text_append_parts` (`Rc::get_mut` in-place `+=`), 2+ part `+=` flattening, and `0..99` fast integer-to-text formatting.
   - `FxBuildHasher` for `Value::Object` maps with `&Value` property/comparison passing.
   - Direct `str_char_code_at`, `str_len_int`, and `str_trim` helpers bypassing `Vec<Value>` dispatch.
   - `fmod_fast` / `fmod_fast_int` integer modulo fast paths up to `2^63`, `floor_div_const` for non-power-of-two `Math.floor(x / K)`, `to_i32` fast paths, single-lookup `vec_bit_op` / `vec_i32_bit_op`, cold `vec_push_cold` outlining, and `codegen-units = 1` in release builds.

---

## 3. Next Planned Improvements (Roadmap)

- **Integer loop-index narrowing**: Narrow `Number(...)`-seeded `for` loop counters when runtime-guarded integer bounds hold, eliminating remaining `numeric_index(f64)` calls.
- **Shape / hidden-class slots for `Value::Object`**: Replace `HashMap<JsText, Value>` with fixed-offset slots for monomorphic objects (e.g. DOM nodes, register maps).
- **Native `Map` / `Set` & `TypedArray`s**: Unboxed `Vec<u8>`/`Vec<i32>`/`Vec<f64>` typed arrays with zero-copy host buffer sharing, plus native `Map`/`Set` for state-space BFS workloads.
- **Cycle GC & Sandboxing**: Mark-sweep / cycle collection for AOT `ArrayHandle`/`Object`, plus per-context execution fuel and memory caps for untrusted browser scripts.
- **Async Host Bindings**: `Future` -> `JsPromise` bridge in `src/host.rs` for `fetch` and streams.

---

## 4. Benchmarks (FerricJS vs Node v24.21.0)

Platform: Linux x86-64 (`glibc 2.39`, `AMD EPYC 9354P`), `rustc 1.98.1`, `Node v24.21.0`. All solvers run the exact same JavaScript source.

### Regression Baselines (`benchmarks/type_specialization.py`, 3-run median)

| Workload | n | Before Typed ms | Current Typed ms | General ms | Node v24.21.0 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Burst Balloons CLI | 96 | 29.39 | **16.93** | 46.85 | 47.63 |
| Shortest Route CLI | 9 | 237.17 | **19.54** | 223.94 | 59.40 |
| Shortest Route search only | 9 | 202.14 | **16.46** | 229.39 | 15.98 |
| Shortest Route search only | 8 | - | **1.66** | 25.70 | 2.48 |

### 30-Problem Algorithmic & DP Suite (`benchmarks/suite30/`, 5-run median)

- **30/30 faster than Node on CLI**; **28/30 faster than Node on solver-only** ([results_final.json](file:///tmp/ferricjs-aoc/benchmarks/suite30/results_final.json)):
  - **Headless Game of Life (`sim-life`)**: **13.35 ms** vs **15.37 ms** Node (`1.15×` solver-only; **15.71 ms vs 63.07 ms** = `4.01×` CLI).
  - **DP highlights**: `dp-egg-drop` `34.21×`, `dp-palindrome-part` `23.86×`, `dp-matrix-chain` `5.76×`, `dp-coin-change` `5.05×`, `dp-lcs` `4.15×`, `dp-lis` `3.41×`, `dp-wildcard` `3.23×`, `dp-rod-cutting` `2.31×`, `dp-knapsack` `2.15×`, `dp-tsp` `1.67×`, `dp-edit-dist` `1.19×`, `dp-subset-sum` `1.14×`.
  - **Graph / Number Theory / String / Search highlights**: `num-gcd-sum` `16.95×`, `graph-bellman` `6.95×`, `num-matpow` `6.79×`, `num-sieve` `5.19×`, `graph-scc` `4.99×`, `str-rabin-karp` `4.88×`, `graph-kruskal` `4.31×`, `graph-topo-dag` `3.56×`, `geom-convex-hull` `2.93×`, `str-anagram-groups` `2.76×`, `graph-floyd` `1.98×`, `graph-dijkstra` `1.77×`, `search-nqueens` `1.50×`, `str-z-algo` `1.36×`, `str-kmp` `1.32×`.
  - Remaining 2 within ~1 ms of Node on solver-only: `num-modexp` (`6.58 vs 6.02 ms`, `0.92×`), `search-sudoku` (`21.89 vs 21.22 ms`, `0.97×`).

### 15 Advent of Code Workloads (`benchmarks/aoc/`, 3-run median)

- **15/15 faster** in `typed` than `--no-type-specialization` (up to **10.35×** on `2022-24` and **7.41×** on `2022-17`).
- **11/15 faster than Node on CLI**; **7/15 faster on solver-only** (highlights: `2024-21` `5.36×`, `2022-17` `3.82×`, `2021-19` `1.77×`, `2023-25` `1.73×`, `2015-22` `1.37×`, `2024-24` `1.32×`, `2020-20` `1.01×`).
- Full tables and reproduction commands are in [AOC-BENCHMARK.md](file:///tmp/ferricjs-aoc/benchmarks/AOC-BENCHMARK.md).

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

## 5. Running Tests & Benchmarks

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
