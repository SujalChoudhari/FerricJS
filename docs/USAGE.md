# FerricJS Usage Guide

FerricJS compiles JavaScript directly to Rust (and native x86-64 executables) via the `shipment` CLI, or embeds JavaScript in a Rust host using the `ferricjs` library crate.

## 1. CLI (`shipment`)

Build `shipment` from the repository root:

```sh
cargo build --locked --bin shipment
```

### Commands

- **Check syntax / module graph without running**:
  ```sh
  ./target/debug/shipment check path/to/script.js
  ./target/debug/shipment check path/to/module.mjs
  ```
- **Check native lowering without writing a Cargo project or running Cargo**:
  ```sh
  shipment check --aot-only input.mjs
  shipment check --vm input.mjs
  ```
  A successful preflight verifies lowering. Use `build` to verify the emitted Rust compiles.
- **Build a native executable (direct AOT compilation, default)**:
  ```sh
  shipment build input.js
  ./input
  ```
- **Build a script without type specialization**:
  ```sh
  ./target/debug/shipment build --release --no-type-specialization input.js -o my-app-general
  ```
  ES modules already use general native lowering. Scripts that need shared lexical bindings can also use general lowering.
- **Emit the generated Rust/Cargo project for inspection**:
  ```sh
  ./target/debug/shipment emit-rust input.js -o generated-project
  ```
- **Build with `FerricVM` forced alongside direct AOT (for dynamic `eval` / `Function` / `globalThis` lookup)**:
  ```sh
  ./target/debug/shipment build --release --vm input.js -o my-vm-app
  ```
- **Forbid bundling `FerricVM` (strictly require pure native AOT)**:
  ```sh
  ./target/debug/shipment build --release --aot-only input.js -o my-aot-app
  ```
- **Build with the embedded Boa engine (for runtime module loading, `ferric:csv`, `rust:*`)**:
  ```sh
  ./target/debug/shipment build --release --embedded module.mjs -o my-embedded-app
  ```

## 2. Direct AOT and hybrid compatibility

Direct builds use Boa at build time to parse JavaScript. The generated program uses FerricJS’s runtime. The parser ships only when a hybrid build needs to parse JavaScript at runtime.

| Area | Supported features |
| --- | --- |
| Language | Lexical bindings, closures, default and rest parameters, classes and private fields, generators, async functions, and `try` / `catch` / `finally` |
| Objects and collections | Prototypes, data and accessor properties, sparse arrays, Proxy / Reflect, Map / Set, and weak collections |
| Built-ins | Math, JSON, Date, RegExp, BigInt, Promise, Temporal, typed arrays, ArrayBuffer and DataView |
| Modules | Relative ES module graphs, live bindings, re-exports, cycles, top-level await, and dynamic imports within the compiled graph |
| Standalone host | `console.log`, `performance.now()`, `readText()` for the first file argument or stdin, plus `ferric:cli` and `ferric:fs` |

These features have varying conformance coverage. See the [pinned Test262 results](../tests/conformance/baseline.md) for the measured cases. `shipment check` validates syntax and applicable module links. Use `shipment build --aot-only` to verify that the program can build directly.

When source such as `eval` or `new Function` requires runtime parsing, the default build can bundle FerricVM and `boa_parser`. `--aot-only` disallows the VM. Use `--vm` to request the VM explicitly or `--embedded` to package the source with Boa. The build output reports which execution path it used.

For a direct build, relative literal `import()` targets can be included at build time and computed specifiers can select a target in the included graph. Hybrid module builds can also resolve supported relative modules from disk. Browser DOM, Node.js APIs and package resolution are outside the standalone host.

## 3. Standalone Host Modules & Rust Crate FFI

Both direct AOT builds (including `--aot-only` and dynamic `import()` in `.js` scripts) and `--embedded` support:

- `ferric:cli` (`args`, `readStdin`, `writeStdout`, `writeStderr`, `exit`)
- `ferric:fs` (`readText`, `writeText`)

Both enforce exact argument counts and strict primitive types (throwing `TypeError` on wrong arity/type or unpaired surrogates, `RangeError` for `exit` outside `0..=255`, and `Error` on I/O failures).

When built with `--embedded`, ES modules (`.mjs`) can additionally import:

- `ferric:csv` (`parse`)
- `rust:<crate>` configured in `ferric.json` next to the entry module (supports synchronous `Result<T, E>` functions over `f64`, `bool`, `String`, and `Vec<u8>` / `Uint8Array`).

## 4. Browser / Host Embedding (`ferricjs` Library)

Embedders create a Boa `Context` with `HostModuleLoader` (which starts empty and rejects `ferric:cli`, `ferric:fs`, and `rust:*` by default) and can optionally install `HostEventLoop` for browser-style timers and microtasks:

```rust
use std::{path::Path, rc::Rc};
use ferricjs::{Context, evaluate_script, host::{HostEventLoop, HostModuleLoader}};

let loader = Rc::new(HostModuleLoader::default());
let mut context = Context::builder().module_loader(loader).build()?;
let event_loop = HostEventLoop::new();
event_loop.install(&mut context)?; // provides setTimeout, clearTimeout, queueMicrotask, performance.now()

evaluate_script(&mut context, "setTimeout(() => console.log('tick'), 0);", Path::new("/page.js"))?;
event_loop.run_until_idle(&mut context)?;
```

See [examples/browser_embed.rs](../examples/browser_embed.rs) and [tests/browser_host.rs](../tests/browser_host.rs) (including a headless timer-driven Game of Life test).
