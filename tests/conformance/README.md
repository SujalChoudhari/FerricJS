# Direct ECMAScript conformance

Build `shipment` and prepare a clean checkout at the pinned Test262 revision. The
runner needs Python 3.10 or later and PyYAML. The generated binaries target the
local Linux host. The focused differential tests use Node.js v24.21.0.

```sh
cargo build --locked --bin shipment
python3 -m venv /tmp/ferricjs-conformance-venv
/tmp/ferricjs-conformance-venv/bin/pip install PyYAML
git init /tmp/ferricjs-test262
git -C /tmp/ferricjs-test262 fetch --depth=1 https://github.com/tc39/test262.git d13898713a32f2078d86b3248e03c3dd5bd8fbcd
git -C /tmp/ferricjs-test262 checkout --detach FETCH_HEAD
```

Run the complete inventory and write the detailed report. This can take several
minutes and produce a report of tens of megabytes. The runner validates the
revision and refuses modified tests and harness files.
It snapshots the compiler before running any variants and records its SHA-256
and the target ECMAScript edition in the JSON report. An in-profile skip stays
in the AOT pass-rate denominator and fails the completion gate.

```sh
/tmp/ferricjs-conformance-venv/bin/python tests/conformance/test262.py \
  /tmp/ferricjs-test262 --jobs 8 --json /tmp/ferricjs-test262-report.json
```

To execute Script and Module cases with the pinned Test262 assertion harness,
enable `--native-harness` and select a focused group. This adds a native
build per supported variant, so a full enabled run takes substantially longer
than the frontend inventory.
Each generated project is built once in its own Cargo target directory. The
runner defaults to `CARGO_PROFILE_DEV_DEBUG=0` and `CARGO_INCREMENTAL=0` to
avoid generating data that would be discarded with that directory. Debug
assertions remain enabled. The report records both settings and honors any
values supplied in the environment.

```sh
python3 tests/conformance/test262.py /tmp/ferricjs-test262 --native-harness \
  --match 'language/expressions/addition/S11.6.1_A3.1_T*' \
  --match 'language/expressions/await/*'
```

The compiler loads `assert.js`, `sta.js`, the async completion helper when
required, and metadata includes as separate scripts in the same native
realm as the test. Each variant starts a fresh process and retains its own
strict or sloppy Script goal or its Module goal. The runner checks the async completion signal. Runtime-negative cases
must exit with an uncaught JavaScript exception whose constructor name
matches the metadata. The remaining `$262` host APIs and dynamic imports outside the precompiled module graph are still pending.

## What the report measures

- A case variant is a file and parse mode. The default selects the pinned suite's
  language, built-ins, Annex B, Intl, staging, and harness test trees. Strict,
  sloppy, raw, and module variants follow the test metadata, and fixtures are
  omitted as cases. Test262 can include features from ongoing standards work.
- Parse-negative cases pass only when the native build frontend returns the
  expected error type during parsing. Those passes are reported separately
  from successful execution of a direct native binary. Module-resolution negatives
  are checked separately.
- Raw cases that can run without a Test262 host build with `--aot-only`.
  The runner verifies the execution path and runs the artifact with an empty
  `PATH`. It distinguishes unsupported lowering, unexpected parse or runtime
  results, timeouts, and failures of the build infrastructure.
- The default inventory reports cases needing harness evaluation as
  **unsupported**. Native harness mode attempts Script and Module variants
  and reports unsupported lowering separately. Their metadata is retained
  in the detailed result. All test execution uses generated native binaries.
- Broader lexical semantics, import attributes, and general
  prototype and accessor semantics are implementation gaps tracked
  in [#26](https://github.com/SujalChoudhari/FerricJS/issues/26). DOM and Node
  APIs belong to separate host compatibility targets.
- The **core** denominator includes all selected `language` and `built-ins`
  variants, including known runtime-source groups that are deferred. The
  **AOT profile** omits the deferred runtime-source cases. Test cases that
  inspect async or generator functions and their intrinsics remain eligible
  unless they execute a dynamic constructor or evaluate runtime source.
  Annex B, Intl, staging, and
  harness self-tests are inventoried as skipped and sit outside both scores.
  The per-feature counters overlap because cases can carry multiple tags.
  These scores describe the selected pinned test variants. The first baseline
  is dominated by negative parser tests and measures limited runtime coverage.

## Regression checks

For a quick Test262 regression check, use the checked-in list of passing
hashbang cases. With `--baseline`, losing a previously passing variant fails
the command. The baseline's revision and selection must match. A full report
produced with `--json` can also serve as a baseline. Existing language failures
are reported without failing the run unless a baseline pass is lost.
Infrastructure errors and timeouts always fail the run.

```sh
/tmp/ferricjs-conformance-venv/bin/python tests/conformance/test262.py \
  /tmp/ferricjs-test262 --match 'language/comments/hashbang/*' \
  --baseline tests/conformance/hashbang-baseline.json
/tmp/ferricjs-conformance-venv/bin/python -m unittest discover -s tests/conformance
bash tests/direct-conformance.sh
bash tests/preview.sh
```

The Node comparison checks evaluation order, coercion, signed zero, infinities,
NaN, uncaught primitive throws, and mutation through array and object aliases
in both compiler modes. It checks that invalid and unsupported JavaScript
preserve the existing executable and that the generated project has no Boa
dependency. The deployment check runs the generated binary offline on clean
Ubuntu 24.04 without Node, Rust, Cargo, or the JavaScript source.

The recorded full inventory is in [baseline.md](baseline.md).

The release completion gate uses the full pinned selection with the native
harness. It fails for unexpected failures, unsupported variants, timeouts,
infrastructure errors, or skips without a documented profile exclusion.
Use the JSON report to track cases that block the gate.

```sh
python3 tests/conformance/test262.py /tmp/ferricjs-test262 \
  --native-harness --require-complete-profile --json /tmp/ferricjs-release-conformance.json
```

## Resume a long run

Pass `--checkpoint-dir PATH` to save each completed batch of 128 variants.
Rerun with the same compiler, corpus, runner, selection, host, and timeout
settings to reuse completed batches. The final JSON report is written
after all selected variants have a result.
