# Generated FerricJS application

Install stable Rust and a system linker, then run:

```sh
cargo build --locked --no-default-features
./target/debug/ferricjs-program
```

Cargo may download dependencies on the first build. With those dependencies cached, add `--offline` to build without network access. The executable embeds the JavaScript source and Boa.
