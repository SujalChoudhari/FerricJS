# FerricJS, Node, Bun, and Deno

All four executors agreed on all **90 fixture answers** across 15 Advent of
Code and 30 algorithmic workloads. Every FerricJS workload built to a
standalone executable through Rust. Cargo dependency checks found no Boa in
the generated projects. The 30 AoC fixture answers also matched the
independent Python oracles.

| Reference runtime | AoC solver wins | AoC end-to-end wins | Algorithm solver wins | Algorithm end-to-end wins |
| --- | ---: | ---: | ---: | ---: |
| Node v24.21.0 | 6/15 | 11/15 | 29/30 | 30/30 |
| Bun 1.4.5 | 4/15 | 10/15 | 29/30 | 30/30 |
| Deno 2.9.6 | 6/15 | 11/15 | 26/30 | 30/30 |

A win means that FerricJS had a lower median on the same stress fixture.
Each measurement used three fresh processes after an untimed correctness
run. The solver prints its elapsed time after parsing input. End-to-end
time includes loading the runtime, parsing input, executing, and exiting.
FerricJS build time and executable size are recorded separately.

The host was Ubuntu 24.04 x86-64 with glibc 2.39 on an AMD EPYC 9354P.
The pinned compiler used Rust 1.98.1 and the Linux preview source at
`e7607c2`. The run shared the host with release builds and other checks,
so close timings varied. The corrected maze and jigsaw cases were rerun
with the same compiler. See the [raw timings, fixture answers, and tool
versions](aoc/results_runtimes.json).

## Correctness fixes found by independent checking

- **2019-18, Many-Worlds Interpretation.** The original search precomputed
  one route to each key and could discard a longer route that avoids a
  locked door. It also allowed a route to pass through an uncollected key
  without collecting it. The solver now caches reachable keys by robot
  position and current key mask, and stops a route when it collects a
  key. The independent stress answer is **48**, which all four
  executors now return.
- **2020-20, Jurassic Jigsaw.** The original synthetic borders allowed
  unrelated tile arrangements. The generator now gives each distinct edge
  a unique pattern and shares corner pixels between touching edges. The
  independently recovered images have roughness **109** (small) and
  **314** (stress). All four executors agree.

[Independent oracle implementations](aoc/fixture_oracles.py) and
[expected AoC answers](aoc/answers.json).

## AOT coverage and specialization

The predecessor at `91dbd61` rejected all 15 AoC solvers during direct
Rust emission. The preview compiler built all 15 with and without type
specialization. On the repeat run, specialization was faster than general
native execution on 14 of 15 workloads. Duet was the exception in that
run. The two native modes ran the same JavaScript and passed the same
oracle checks. The [A/B results](aoc/results_ab_verified.json) retain the
individual per-workload measurements.

## Shortest Route, Burst Balloons, and profiles

Both native modes matched Node and the independent brute-force checks and ran
offline on clean Ubuntu 24.04. On the nine-city Shortest Route fixture, the
solver took **25.03 ms specialized**, **461.18 ms general**, and **28.57 ms
in Node**. The generated specialized search accepts `&mut Vec<f64>` and uses
`vec_get_int` and `vec_set_int` for the swaps. The 96-item Burst Balloons CLI
took **37.88 ms specialized**, **78.57 ms general**, and **88.99 ms in Node**.

Callgrind 3.22 reports instruction counts rather than elapsed time. The profiles
below account for hotspots on AoC cases where one of the reference runtimes
had a faster measured solver. Small inputs can overrepresent startup and setup.

| AoC workload | Profile fixture | Examples of measured instruction share |
| --- | --- | --- |
| 2016-11 | Small | Generic property get 10.9%, method dispatch 5.6% |
| 2017-18 | Stress | Generic property get 25.1%, array element read 10.5%, generic set 7.8% |
| 2018-23 | Small | Array element read 11.4%, numeric conversion 8.5%, generic get 6.9% |
| 2019-18 | Corrected stress | Collection into a numeric vector 10.2%, generic get 6.8%, numeric conversion 6.0% |
| 2020-20 | Corrected stress | Generic get 18.7%, array element read 13.4%, numeric conversion 10.4% |
| 2021-23 | Small | Generic get 11.7%, conversion to primitive text 8.2% |
| 2022-16 | Small | Generic get 13.2%, array element read 12.9%, numeric conversion 8.0% |
| 2022-24 | Small | Nested numeric array read 25.4% |
| 2023-12 | Small | Numeric conversion 6.8%, generic addition 4.8%, value cloning 4.4% |

Reusable optimization targets are guarded property accesses and numeric reads
that avoid unnecessary boxing, and fewer allocations for multidimensional data.

## Reproduce

```sh
cargo build --locked --bin shipment
python3 benchmarks/aoc/fixture_oracles.py | diff -u benchmarks/aoc/answers.json -
python3 benchmarks/aoc/compare_runtimes.py --repetitions 3 \
  --bun "$(command -v bun)" --deno "$(command -v deno)" \
  --json-out /tmp/ferricjs-runtime-comparison.json
python3 benchmarks/aoc/run_suite.py --repetitions 3 --json-out /tmp/ferricjs-aoc-ab.json
python3 benchmarks/type_specialization.py --repetitions 3 --deployment
```

The runtime runner uses the same JavaScript input adapter for Node, Bun,
and Deno. Deno receives read permission for the repository checkout.

## Repeat run after native modules and async functions

The compiler at `9c9cb1b` again built all 45 workloads directly and matched
all 90 fixture answers against Node v24.21.0, Bun 1.4.5, and Deno 2.9.6. The
repeat used the checksummed compiler with SHA-256
`b4dedc2c8a4e63b88ad6a0cc323b025d540d34cf0d3b7bbd46fab9b8ca63c708`.
There were no build, answer, or timing errors. Three samples per workload
gave the following counts.

| Runtime | AoC solver wins | AoC end-to-end wins | Algorithm solver wins | Algorithm end-to-end wins |
| --- | ---: | ---: | ---: | ---: |
| Node | 5/15 | 11/15 | 28/30 | 30/30 |
| Bun | 4/15 | 9/15 | 26/30 | 30/30 |
| Deno | 4/15 | 11/15 | 27/30 | 30/30 |

The newer async and module fixtures also produced identical output on
FerricJS, Node, Bun, and Deno. Those fixtures exercise Promise ordering and
cyclic modules independently of the performance battery.

## Repeat run after prototypes and parameter initializers

The compiler at `5b7ee13` used SHA-256
`dd9f6ff1d7c66a4140bcd22c737f9073e6545b9b56ab5064dae312990b384a3a`.
The same Ubuntu host and three samples per stress fixture were used.

All four executors agreed on all 90 answers across the 45 workloads.
All FerricJS workloads built directly without a Boa dependency. The
[raw results](aoc/results_runtimes_5b7ee13.json) include every answer,
timing sample, and compiler and runtime version. There were zero errors.

| Runtime | AoC solver wins | AoC end-to-end wins | Algorithm solver wins | Algorithm end-to-end wins |
| --- | ---: | ---: | ---: | ---: |
| Node v24.21.0 | 6/15 | 11/15 | 28/30 | 30/30 |
| Bun 1.4.5 | 6/15 | 10/15 | 28/30 | 30/30 |
| Deno 2.9.6 | 4/15 | 11/15 | 30/30 | 30/30 |

The separate language fixtures exercised function and var bindings, default
and rest parameters, control flow, sparse arrays, ordinary prototypes, and
Promise jobs. Their stdout matched across all four executors. The closure
fixture matched on FerricJS, Node, and Deno. Running that file directly
with Bun 1.4.5 exited with status 1 before executing the fixture because
Bun diagnosed the assignment to `const fixed`. The other three executed
the fixture and caught the `TypeError`.

The workload battery measures correctness and timing for those workloads.
The [pinned Test262 baseline](../tests/conformance/baseline.md) lists the
remaining language coverage gaps.

## JSON Lines CLI Showcase (`#64`)

Measured on Ubuntu 24.04 x86-64 comparing `shipment build --release --aot-only examples/jsonl/main.mjs` (`ferricjs 0.1.1`) against `node v24.21.0` running the same `args.mjs`, `records.mjs`, and `format.mjs` modules:

- **FerricJS AOT compilation time (cold release target):** `44.61 s`
- **FerricJS AOT binary size:** `4,398,552` bytes (`4.19 MiB`)

| Workload | Executor | Median (ms) | Range (ms) | Peak RSS (KiB) |
| --- | --- | ---: | ---: | ---: |
| Tiny (4 lines, `--filter level=error`) | FerricJS AOT | 3.64 | 3.22 – 5.29 | 5,248 |
| Tiny (4 lines, `--filter level=error`) | Node v24.21.0 | 46.27 | 42.98 – 121.59 | 48,316 |
| Large (10,000 lines, `--filter level=error`) | FerricJS AOT | 66.64 | 60.99 – 72.73 | 11,272 |
| Large (10,000 lines, `--filter level=error`) | Node v24.21.0 | 67.81 | 64.86 – 79.54 | 57,708 |

- **Cold start & footprint:** The standalone AOT binary starts ~12.7× faster (`3.64 ms` vs `46.27 ms`) and uses ~9.2× less peak memory (`5.1 MiB` vs `47.2 MiB`) than Node on the 4-line input.
- **Sustained throughput:** After adding a single-pass `RegExp.prototype[Symbol.split]` fast path (eliminating the per-character `regexp_exec` scan), FerricJS AOT processes 10,000 JSONL lines in `66.64 ms` (matching Node's `67.81 ms`) while using ~5.1× less peak RSS (`11.0 MiB` vs `56.4 MiB`).
