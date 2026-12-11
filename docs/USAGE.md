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
- **Build a native executable (direct AOT compilation, default)**:
  ```sh
  shipment build input.js
  ./input
  ```
- **Build without type specialization (general native `Value` lowering)**:
  ```sh
  ./target/debug/shipment build --release --no-type-specialization input.js -o my-app-general
  ```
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
- **Build with the embedded Boa engine (for runtime module loading, `ferric:*`, `rust:*`)**:
  ```sh
  ./target/debug/shipment build --release --embedded module.mjs -o my-embedded-app
  ```

## 2. Direct AOT JavaScript Subset

The default direct compiler produces standalone Rust binaries with **zero Boa engine dependency**:

- **Bindings & Control Flow**: `let`, `const`, named functions and recursion, `for`, `while`, `break`, `continue`, `if`/`else`, ternary `?:`, short-circuiting `&&`/`||`.
- **Operators**: arithmetic (`+`, `-`, `*`, `/`, `%`, `**`), bitwise (`&`, `|`, `^`, `~`, `<<`, `>>`, `>>>`), `++`/`--` (locals and array elements), compound assignments (`+=`, `-=`, `*=`, `%=`, `|=`, `^=`, `&=`, etc.).
- **Builtins & Methods**:
  - `Math.{abs, floor, ceil, trunc, round, sqrt, pow, imul, min, max}`
  - `Number(...)`, `parseInt(...)`, `String(...)`, `String.fromCharCode(...)`, `Object.keys(...)`, `new Array(n)`
  - Array methods: `push`, `pop`, `shift`, `slice`, `fill`, `join`, `reverse`, `indexOf`, `includes`
  - String methods: `length`, `trim`, `split`, `charCodeAt`, `charAt`, `slice`, `substring`, `indexOf`, `startsWith`, `endsWith`, `includes`, `replaceAll`
  - Host helpers: `readText()` (reads first CLI file path or stdin), `performance.now()`, `console.log(...)`

Native function declarations, arrow functions, and anonymous function expressions can capture lexical
bindings, including later declarations in the same scope. Reading those
bindings before initialization throws a catchable ReferenceError. Closures share mutable captures, and a lexical
`for` loop creates a new captured binding for each iteration. These programs
use the general native lowering. Simple identifier parameters support default
expressions and rest arrays. Defaults are evaluated left to right when their
arguments are missing or `undefined`. Named function expressions, block-level
function declarations and destructured parameters remain outside this subset.
A call such as `object.method()` passes the object as `this`, including for
computed names and inherited methods. Arrows capture the enclosing `this`.
A bare strict call receives `undefined`. A bare sloppy call receives the
same native global object as `globalThis`. The global object and boxed
primitive prototypes currently expose a subset of standard properties.
Explicit throws preserve their JavaScript values across calls and can be
handled by native `try`, `catch`, and `finally`.

Ordinary functions can be called with `new`. The resulting object uses the
constructor's `prototype` when it is an ordinary object, and an explicit
object return replaces the constructed receiver. `new.target` is available
inside functions and captured by nested arrows. `instanceof` follows ordinary
prototype chains. Object literals support ordinary and async method syntax
with dynamic receivers. Classes, `super`, and exotic prototype chains
remain pending.

Callable values share `Function.prototype`. The prototype provides
`.call(receiver, ...args)` and `.apply(receiver, arrayLike)`, and its
constructor link is available for reflection. Ordinary objects can
inherit from callable prototypes. `new String(value)` creates a wrapper
with indexed characters, a read-only length, and room for own properties.
Runtime-created JavaScript through direct/indirect `eval` and `Function` / `AsyncFunction` / `GeneratorFunction` / `AsyncGeneratorFunction` automatically bundles `FerricVM` (+ `boa_parser`) alongside native AOT with a build-time warning (pass `--aot-only` to forbid bundling the VM/parser, or `--vm` to force `FerricVM` — e.g. for precompiled `function*` / `async function*` without shipping `boa_parser`).

For runtime `import(specifier)` in `.mjs` builds (when not `--aot-only`):
- Precompiled modules in the static graph are checked first (preserving singleton module identity).
- On a miss, `FerricVM` resolves relative `./` and `../` paths from the referrer on disk, caches by canonical path, and evaluates `.js` / `.mjs` modules (supporting static `import`, `export const`/`let`/`function`/`default`, and top-level `await`), propagating `TypeError` / `SyntaxError` rejections as Promise rejections.

The direct runtime provides `Object.prototype.toString`, generic `Array.prototype.map` for
arrays and ordinary array-like objects, and compact `JSON.stringify`
for native values. JSON replacers and indentation are pending.

The native runtime provides `Error`, `EvalError`, `RangeError`,
`ReferenceError`, `SyntaxError`, `TypeError`, and `URIError`. They support
calls and construction, prototype identity, optional messages and causes,
and `Error.isError`. A runtime-generated error uses the same constructor
as the equivalent error created by JavaScript. Aggregate errors and
error subclasses remain pending.

A `.mjs` entry can also use direct compilation with static relative imports.
The compiler links live named and default bindings, star re-exports, and
namespace objects before evaluating the modules. Top-level await suspends dependent
modules while independent dependencies can run, including in cyclic
graphs. A rejected async module prevents its dependents from evaluating.
The standalone process reports a pending module error if its native job
queue drains before the entry module settles.

Inside a directly compiled module, `import(specifier)` loads targets from the
precompiled graph. Relative string literals add their linkable target and
its dependencies at build time. Computed strings can select a target
already in the graph. An unavailable target rejects with a `TypeError`.
Repeated imports share the same namespace, live exports, and evaluation
result. Import attributes and runtime loading of new source are outside
this path.

Ordinary objects support inherited data-property reads, `Object.create`,
`Object.getPrototypeOf`, `Object.setPrototypeOf`, and own-property checks.
Explicit prototype objects must be ordinary objects or null. Accessors and
the full set of built-in prototypes remain outside the direct subset.

Direct builds support async function declarations, async arrows, and
anonymous async function expressions. Calling one runs the body to its first
`await` or completion. Resumptions and Promise callbacks run in FIFO jobs.
The standalone driver drains those jobs after the entry finishes. The native
Promise subset includes construction, `resolve`, `reject`, `then`, and
`catch`. Host rejection reporting and browser event integration remain
outside this direct subset.

## 3. Standalone Embedded Modules & Rust Crate FFI

When built with `--embedded`, ES modules (`.mjs`) can import:

- `ferric:cli` (`args`, `readStdin`, `writeStdout`, `writeStderr`, `exit`)
- `ferric:fs` (`readText`, `writeText`)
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

See [examples/browser_embed.rs](file:///tmp/ferricjs-aoc/examples/browser_embed.rs) and [tests/browser_host.rs](file:///tmp/ferricjs-aoc/tests/browser_host.rs) (including a headless timer-driven Game of Life test).
