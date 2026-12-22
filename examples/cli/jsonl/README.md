# JSON Lines summary

Count JSON objects in a file or from stdin. Pass `--field KEY` to count the
objects that have that field, including fields with null values.

```sh
shipment check --aot-only examples/cli/jsonl/main.mjs
shipment build --release --aot-only examples/cli/jsonl/main.mjs -o jsonl-summary
./jsonl-summary --field city examples/cli/jsonl/events.jsonl
cat examples/cli/jsonl/events.jsonl | ./jsonl-summary --field city -
```

Both invocations print `{"records":3,"matched":2}`. Blank lines are ignored.
Malformed records report the physical line number on stderr and exit with
status 1. Omit the field filter to count all records.

The entry imports I/O from `ferric:cli` and `ferric:fs`. The command and
record handling live in local ES modules. The Node reference entry uses
the same command and record modules.

Run the fixture with `bash tests/jsonl-showcase.sh`. Set
`FERRIC_TEST_DOCKER=1` to verify the executable in an offline Ubuntu 24.04
container.
