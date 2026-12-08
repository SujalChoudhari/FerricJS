# FerricJS

FerricJS is an early-stage project for turning JavaScript into native executables through Rust. Its command-line tool is called `shipment`.

The starter packages a single classic JavaScript file into a native executable with the [Boa JavaScript engine](https://boajs.dev/) built in. You need Rust and Cargo to build it. The finished executable contains the script and runs without Node.js, Rust, or the original JavaScript file on a compatible system.

## Try it

Use a stable Rust toolchain and a system linker. The starter is tested on x86-64 Linux.

```sh
cargo run --locked --bin shipment -- check examples/hello.js
cargo run --locked --bin shipment -- build examples/hello.js -o hello
./hello
```

The example prints `Hello from JavaScript and Rust!`.

To see the generated Rust project, use `emit-rust`. Cargo can build it independently.

```sh
cargo run --locked --bin shipment -- emit-rust examples/hello.js -o generated-hello
cd generated-hello
cargo build --locked --no-default-features
./target/debug/ferricjs-program
```

`shipment check` can also parse ES modules, which default to the module parse goal for `.mjs` files. Building module graphs is planned. The standalone runtime supports console output and Promise jobs. Browser APIs such as the DOM and Node.js APIs such as `require` are outside its scope.

## Where it’s going

The goal is to keep standard JavaScript valid and preserve its behavior. FerricJS will generate Rust functions directly where it can preserve those semantics, with the embedded engine handling broader JavaScript. A future browser could use the same runtime as a library and supply its own Web APIs.
