<p align="center">
  <img src="assets/ferricjs-logo.png" alt="FerricJS" width="680" />
</p>

# FerricJS

FerricJS is an early-stage project for turning JavaScript into native executables through Rust. Its command-line tool is called `shipment`.

By default, `shipment` compiles supported JavaScript to Rust and uses Cargo and `rustc` to produce a native executable. The direct binary runs without the original JavaScript files, a JavaScript engine, or the Rust toolchain. The optional `--embedded` mode packages JavaScript with the [Boa engine](https://boajs.dev/) for wider language coverage.

## Try it

Download `shipment` from the [GitHub releases page](https://github.com/SujalChoudhari/FerricJS/releases). The Linux preview uses Ubuntu 24.04 x86-64 with glibc 2.39. Building applications with `shipment` requires Rust and Cargo 1.98.1 and a system C linker.

```sh
shipment build examples/aot/numbers.js
./numbers
```

Build from source with `cargo build --locked --bin shipment`. See the [Linux release guide](docs/RELEASE.md) for checksum verification and the release gate.

### Try the embedded compatibility mode

```sh
cargo run --locked --bin shipment -- check examples/hello.js
cargo run --locked --bin shipment -- build --embedded examples/hello.js -o hello
./hello
```

The example prints `Hello from JavaScript and Rust!`.

To see the generated Rust project, use `emit-rust`. Cargo can build it independently.

```sh
cargo run --locked --bin shipment -- emit-rust --embedded examples/hello.js -o generated-hello
cd generated-hello
cargo build --locked --no-default-features
./target/debug/ferricjs-program
```

`shipment check` can also parse ES modules, which default to the module parse goal for `.mjs` files. Embedded builds accept local module graphs with explicit relative import specifiers. The standalone runtime supports console output and Promise jobs. Browser APIs such as the DOM and Node.js APIs such as `require` are outside its scope.

## Where it’s going

The goal is to keep standard JavaScript valid and preserve its behavior. FerricJS generates Rust functions and control flow for a subset of classic JavaScript. The embedded engine handles broader JavaScript. A future browser could use the same runtime as a library and supply its own Web APIs.

## Check compatibility and packaging

Run `cargo test --locked` for CLI integration tests. After `cargo build --locked --bin shipment`, run `bash tests/reference.sh` with Node.js **24.21.0** to compare the syntax fixtures. Run `bash tests/packaging.sh` to compare the two build workflows offline using the Cargo cache from the initial build.

The fixture set covers selected classic, strict, and module syntax cases, and uses [Test262's Annex B coverage](https://github.com/tc39/test262/tree/main/test/annexB) and [Boa's upstream compatibility results](https://github.com/boa-dev/boa#conformance) as references. Boa 0.22.0 rejects two cases that Node accepts in classic scripts, an unbraced function declaration inside a sloppy `if` and an HTML-like line comment. The comparison records that gap explicitly. Boa parse errors identify the engine and retain its location when available. An embedded build of a module entry validates and links its local imports before embedding the graph. It executes module bodies only when the executable runs.

For an upstream syntax fixture, set `TEST262_ROOT` to a Test262 checkout at revision `169bb1606b2fa39589677883e833eb5ebf210cd9` when running `tests/reference.sh`.

### Try the diagnostics

Run these commands from the repository root after building `shipment`.

```sh
# Checks a module without running it. Success is silent.
./target/debug/shipment check examples/conformance/module.mjs

# Boa reports a known legacy syntax limitation with the original line and column.
./target/debug/shipment check examples/conformance/legacy.js

# This classic script builds, then fails when you run it.
printf 'throw new Error("intentional failure");\n' > /tmp/ferricjs-runtime-example.js
./target/debug/shipment build --embedded /tmp/ferricjs-runtime-example.js -o /tmp/ferricjs-runtime-example
/tmp/ferricjs-runtime-example
```

The last command exits with status 1 and prints the original JavaScript path, error message, and any location Boa provides.

## Build and embed ES modules

```sh
cargo run --locked --bin shipment -- build --embedded examples/modules/main.mjs -o modules-demo
./modules-demo
cargo run --locked --example embedded
```

The module example uses a re-export, a cycle, and a live binding. It prints `counter initialized`, `live binding: 2`, and `promise: 2` on stdout, and `diagnostic: example` on stderr. The runtime loads modules from the embedded graph. An import outside that graph fails rather than reading from disk. Build-time dependencies use explicit relative JavaScript paths. Package names, URL specifiers, and import attributes are outside this preview.

The standalone host uses Boa's console formatting, with errors on stderr and logs on stdout. It drains queued Promise jobs. An uncaught exception, a rejected module entry, or an entry still pending after the queue drains exits with status 1. Detached unhandled Promise rejections produce no message and do not change the exit status in this preview.

The Rust example registers a host callback, runs two scripts in one context, and drives the jobs explicitly. An embedder can configure Boa's module loader on that context. The library returns evaluation errors or a module Promise to the caller.

## Try direct compilation

```sh
cargo run --locked --bin shipment -- build examples/aot/numbers.js --aot-only -o numeric-demo
./numeric-demo
```

The example logs `2`, `3`, `7`, `NaN`, `Infinity`, and `-0` on separate lines. It demonstrates left-to-right argument evaluation and Boolean short-circuiting. The skipped branch would have logged `9999`.

The direct compiler supports a subset of classic scripts with non-shadowing `let` and `const` bindings, named functions and recursion, `while`, conditionals, numeric operations, truthiness and short-circuiting, UTF-16 strings, arrays, and plain objects with own data properties. Arrays support indexed reads and writes, `length`, `push`, and `pop`. Strings support indexed reads, `length`, `trim`, and `split` with a string separator. The direct runtime provides a standalone `readText()` host call that reads the first file argument or stdin when the argument is absent or is `-`.

Both `build` and `emit-rust` print the execution path they selected. The direct artifact uses Rust and an ECMAScript number formatter. It has no Boa dependency. Both commands default to direct compilation. Unsupported syntax is diagnosed before publication, leaving any previous output intact. `build --aot-only` remains an explicit spelling of the default. Direct builds also support closures created by arrow functions and anonymous function expressions, as well as explicit `throw` and `try` / `catch` / `finally`. Direct builds also link synchronous ES modules with relative imports. Native builds also support async functions with `await` and a Promise job queue. Choose `--embedded` for top-level await, dynamic import, and the `ferric:` and `rust:` module APIs. The direct runtime uses shared handles to preserve array and object identity. Cycles are not reclaimed by the direct runtime yet, Plain objects support explicit prototype chains and own-property checks. Accessors and general coercion are outside the tested subset.

For an embedded host, keep live Boa object handles in Rust while the host still needs them. Store captured JavaScript values in Boa's trace-aware callback captures. A host chooses the context, module loader, and job checkpoints. The heap fixtures verify that live handles and queued captures survive collection and that unreachable cycles are reclaimed.

## Linux preview checks

With the CLI built and Cargo dependencies cached, run:

```sh
cargo test --locked
bash tests/reference.sh
bash tests/packaging.sh
bash tests/aot.sh
bash tests/preview.sh
```

The reference check uses Node 24.21.0. The deployment check uses Docker. It copies only the two executables into an Ubuntu 24.04 container with networking disabled, checks that the language toolchains are absent, and verifies output. The runtime needs compatible Linux system libraries. The preview establishes Ubuntu 24.04 as the deployment baseline; other platforms and older glibc releases have no verified baseline yet.

## Build a standalone CSV tool

```sh
cargo run --locked --bin shipment -- build --embedded examples/cli/summary.mjs -o csv-summary
./csv-summary examples/cli/people.csv
./csv-summary < examples/cli/people.csv
```

Both invocations print `{"columns":["name","age"],"rows":2}`. Missing files and malformed CSV produce a message on stderr and status 1. The example also accepts `-` for stdin.

| Import | Exports |
| --- | --- |
| `ferric:cli` | `args(): string[]` omits the executable name. `readStdin(): string` reads UTF-8 until EOF. `writeStdout(text)` and `writeStderr(text)` write UTF-8 as given, including any newline you pass. `exit(code)` flushes output and terminates the process with an integer status from 0 to 255. |
| `ferric:fs` | `readText(path): string` and `writeText(path, text): void` use UTF-8 and the process's filesystem permissions. Relative paths are relative to the working directory. |
| `ferric:csv` | `parse(text): string[][]` parses comma-separated records, including quoted fields, through Rust's `csv` crate. It returns all rows, including the header when present, and rejects malformed quoting or inconsistent record lengths. |

Each module is imported explicitly in a standalone ES module. I/O and parsing failures throw JavaScript errors.

## Link a local Rust crate

```sh
cargo run --locked --bin shipment -- check examples/native/report.mjs
cargo run --locked --bin shipment -- build --embedded examples/native/report.mjs -o native-report
./native-report
```

The example imports `ratio`, `label`, `positive`, and `reverse` from `rust:my_stats`. It prints a JSON report, then `division by zero` from a Rust error caught in JavaScript. The executable runs after the Rust crate and JavaScript sources are removed.

Configure crates in `ferric.json` next to the entry module. Each `crates` key defines the suffix of `rust:<key>`. Specify the crate directory relative to the manifest, its Cargo package name, and the signatures of its public functions. See [the example manifest](examples/native/ferric.json). Cargo links the configured crate at build time. An emitted Cargo project with native imports uses the configured local crate paths and needs them when rebuilt.

The supported Rust function shape is a synchronous public function returning `Result<T, E>` where `E: Display`. The signature names `number`, `boolean`, `string`, and `bytes` correspond to Rust `f64`, `bool`, `String`, and `Vec<u8>`, and to JavaScript Number, Boolean, String, and `Uint8Array`. Argument count and types are checked without coercion. Strings cross as owned UTF-8 and reject unpaired surrogates. Byte arrays are copied in both directions, including only the visible bytes of a view. `Err` becomes a JavaScript exception.

`shipment check` links the JavaScript module graph to validate imports and invokes Cargo check for configured native bindings. `shipment emit-rust --embedded` produces `ferric-native.d.ts`, which can be included in an editor's TypeScript project. These imports use the embedded Boa path.

## Embed a host without standalone capabilities

Run `cargo run --locked --example browser_embed` for a minimal browser-style host. The host chooses its context and module loader. An empty `HostModuleLoader` runs ordinary JavaScript and reports which import is unavailable. Standalone executables opt into the I/O modules, and their Rust crate imports come from explicit application configuration.

A browser can use its own Boa module loader for URL resolution under its origin and network policies. Register host functions or modules for APIs such as timers and `fetch`. A host schedules timer callbacks and network completions on its own event loop and drives JavaScript jobs at its chosen checkpoints. Build tooling runs in `shipment`. A browser host can depend on the library with default features disabled.

To exercise the new executables, build `shipment` once and run `bash tests/standalone-host.sh`. The test uses Cargo's local cache.

## Solve and benchmark algorithm problems

Build the command-line tool, then compile each example directly:

```sh
cargo build --locked --bin shipment
cat examples/algorithms/burst-balloons.js examples/algorithms/burst-balloons-cli.js > /tmp/burst-balloons.js
./target/debug/shipment build --release /tmp/burst-balloons.js -o /tmp/burst-balloons
/tmp/burst-balloons examples/algorithms/balloons.txt
./target/debug/shipment build --release examples/algorithms/shortest-route.js -o /tmp/shortest-route
/tmp/shortest-route < examples/algorithms/routes.txt
```

The examples return **167** for LeetCode 312, Burst Balloons, and **605** for Advent of Code 2015 Day 9, Part 1. The first uses cubic interval DP. The second enumerates routes in factorial time by swapping each chosen city out of the available prefix and updating the distance as it recurses.

Run the correctness checks, timing comparison, and optional clean Linux deployment check with Python 3, Node.js 24.21.0, and Docker:

```sh
python3 benchmarks/native_algorithms.py --deployment
```

See the [benchmark method and measurements](benchmarks/RESULTS.md).

### Inspect generated Rust and type specialization

`shipment emit-rust input.js -o generated` runs the Boa frontend and FerricJS lowering, then writes a Cargo project. See `generated/src/main.rs` for the translated application and build it with `cargo build --locked --manifest-path generated/Cargo.toml`.

The first inference pass specializes proven numeric and Boolean locals and consistent named-function signatures. It joins facts across assignments and calls, including recursion. Mixed types still use the general native value representation. Pass `--no-type-specialization` to `emit-rust` or `build` to inspect or run the general lowering directly. The same option is available on `benchmarks/native_algorithms.py`.

The array pass recognizes array values in locals and named calls. Proven numeric literals start with packed `f64` storage, and numeric appends and indexed operations can use a typed array handle. A mixed write or a hole switches that same shared array to general storage. The current analysis joins writes conservatively across the function and recognizes literal dead branches. It does not infer bounds for arbitrary indexing or general object shapes.

Run `bash tests/inference.sh` to compare emitted types and runtime behavior against Node, including mixed writes through aliases. Run `python3 benchmarks/type_specialization.py --deployment` for the A/B comparison of optimized typed and general builds, with algorithm-only and full CLI timings. See [the recorded results](benchmarks/TYPE-SPECIALIZATION.md).

## Documentation

- [Usage Guide](docs/USAGE.md) — `shipment` CLI, direct AOT JavaScript subset, embedded modules, and browser/host embedding (`HostEventLoop`).
- [Development & Performance](docs/DEVELOPMENT.md) — compiler architecture, implemented optimizations, roadmap, and benchmark summaries.
- [Direct ECMAScript Conformance](tests/conformance/README.md) — pinned Test262 baseline and native regression checks.
- [AoC & 30-Problem Benchmarks](benchmarks/AOC-BENCHMARK.md) — detailed 15-problem AoC and 30-problem algorithmic/DP results vs Node.js.
