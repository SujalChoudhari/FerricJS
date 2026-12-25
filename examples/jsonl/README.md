# JSON Lines CLI (Direct AOT Showcase)

A multi-module JSON Lines filter and summary utility compiled to a standalone native executable with `ferric:cli` and `ferric:fs` (no Boa or FerricVM runtime).

## Build

```sh
./target/release/shipment build --release --aot-only examples/jsonl/main.mjs -o jsonl
```

## Usage

Filter a file by a field value:

```sh
./jsonl --filter level=error examples/jsonl/sample.jsonl
```

Example output:

```text
{"id":2,"level":"error","service":"billing"}
{"id":4,"level":"error","service":"api"}
Summary: 2 matched / 4 total
```

Read from `stdin`:

```sh
cat examples/jsonl/sample.jsonl | ./jsonl --filter service=auth
```

Malformed JSON exits with status `1` and reports the 1-based record number on `stderr`:

```sh
printf '{"id":1}\n{bad}\n' | ./jsonl
# stderr: jsonl: malformed JSON at record 2: ...
```
