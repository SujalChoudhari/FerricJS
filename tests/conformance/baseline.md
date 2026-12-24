# Initial native Test262 baseline

Test262 revision `d13898713a32f2078d86b3248e03c3dd5bd8fbcd`, with the default
selection and direct compiler. The runner selected 53,849 files and 103,454
file-and-mode variants. The command and scoring rules are in
[Direct ECMAScript conformance](README.md).

| Result | Variants |
| --- | ---: |
| Passed during parsing | 8,652 |
| Passed by running a native executable | 4 |
| Unsupported | 82,938 |
| Failed | 20 |
| Skipped | 11,840 |
| Timeout or infrastructure error | 0 |

The core pass rate was **9.387%** (8,656 / 92,216). The AOT profile pass rate
was **9.448%** (8,656 / 91,614). The skips include 602 core variants in the
deferred runtime-source groups. Both rates are dominated by expected parse
rejections and provide little evidence about execution coverage.

The biggest immediate gaps are Test262 realm and harness evaluation
(71,625 variants), async harness and job completion (10,643), native module
linking and the Test262 host (628), and typed runtime diagnostics (41).
One raw case was rejected by native lowering. The 20 failures are cases
where the parser accepted invalid syntax involving destructuring or
`using` declarations. Track runtime and lowering work in
[#26](https://github.com/SujalChoudhari/FerricJS/issues/26).

## Recheck after synchronous module linking

The same 103,454 variants at the same Test262 revision passed the regression
gate after native synchronous module support landed. The runner recorded
8,652 expected parse rejections, 23 expected module-resolution rejections,
and five successful native executions. It recorded 82,913 unsupported
variants, 21 failures, 11,840 skips, and zero timeouts or infrastructure
errors. The core pass rate was **9.413%** and the AOT profile pass rate was
**9.475%**. This run primarily measures the frontend. Most positive variants
still require a conforming Test262 harness host.

## Resource declaration early errors

The `using` and `await using` syntax selection at the same pinned revision
passed all 100 parse-negative variants. The remaining 40 variants require
the Test262 harness, including 13 async variants. The CLI also checks
resource declarations in imported source during module graph loading.

A full rerun after the resource declaration checks passed the regression
gate. It recorded 8,694 passes, 82,913 unsupported variants, 7 failures,
and 11,840 skips. Five cases successfully ran native binaries. The AOT
profile pass rate was **9.490%** (8,694 of 91,614 variants).

The follow-up object-rest syntax check passed the six formerly failing
trailing-comma variants. It validates the assignment, for-in, and for-of
forms, while keeping trailing commas in object spread expressions legal.

The full rerun with both fixes passed the regression gate. Of 103,454
variants, 8,700 passed, 82,913 were unsupported, 11,840 were skipped, and
one failed. There were zero timeouts or infrastructure errors. The AOT
profile pass rate was **9.496%** (8,700 of 91,614 variants). The passes
include 8,672 parse-negative variants, 23 resolution-negative variants,
and five native executions. The remaining failure uses `import defer`
and expected a resolution error, but the frontend rejected its syntax.

## Native Test262 harness

The opt-in native harness compiles the pinned `assert.js`, `sta.js`,
async support script, and test-specific includes as separate Scripts in
the test's native realm. The `language/expressions/await/*` selection
passed 32 of 44 variants. That includes 26 successful native executions
and six expected parse rejections. Twelve variants still require
unsupported lowering. There were no failures, timeouts, or
infrastructure errors.

A combined selection of addition, await, and Array.prototype.map recorded
78 passes out of 217 variants, including 72 successful native
executions. The run recorded 129 unsupported variants and 10 failures,
all in the array map selection. The failures include array named
properties, calls through unimplemented array methods, and object
coercion. The selection passed the regression gate against its first
native harness run.

With typed runtime exception checking enabled, the Script selection for
`let` and `const` use before initialization and line-terminator comments
passed all 24 native executions. That includes 22 expected runtime
exceptions (eight `ReferenceError` and 14 `Test262Error`) and two regular
execution variants.

The native module harness passed 13 of 37 module evaluation variants,
including two expected runtime exceptions. The other 24 variants require
additional lowering. This selection recorded zero failed variants and
includes a dependency evaluation order check. An offline Ubuntu 24.04
test also checked that module dependencies and Script harness helpers
share live global bindings.

## Native top-level await

With `--native-harness --match 'language/module-code/top-level-await/*'`,
the pinned suite passed 133 of 253 variants. The passes comprise 125
native executions and eight parse negatives. The remaining 120 variants
require additional lowering. The run recorded zero failures, timeouts,
or infrastructure errors. The multi-module fixture matched Node, Bun,
and Deno, and the native success and rejection fixtures ran in an
offline Ubuntu 24.04 container after the source tree was removed.

## Native dynamic import

A 12-variant selection covering self-imports, dynamic resolution, and
async module ordering recorded five native passes, seven unsupported
variants, and zero failures. The module traversal change retained all
133 previously passing top-level-await variants in the 253-variant
regression run. An offline Ubuntu 24.04 build loaded a package-only
target with top-level await, reused a static namespace on dynamic import,
and cached both successful and rejected evaluations.

## Native Error constructors

The first `built-ins/Error/*` and `built-ins/NativeErrors/*` run passed
110 of 374 variants, with 254 unsupported variants and ten runtime
failures. Rechecking the ten failures after updating method metadata,
prototype helpers, and string coercion produced eight passes. The
two remaining failures exercise `Error.constructor.length` through the
shared Function prototype. A separate dynamic import selection passed
seven of 12 variants, up from five, including a typed runtime rejection.

## Native Function prototype

The `Function.prototype.call` and `apply` selection, together with two
Error reflection files, initially passed 30 of 182 variants. It recorded
144 unsupported variants and eight failures. All eight failures passed
on a targeted rerun after allowing callable prototypes and boxed String
receivers. All four Error reflection variants passed, including the
previously failing `Error.constructor.length` variants.

The complete 182-variant regression rerun passed 38 native executions
with 144 unsupported variants and zero failures. All 30 prior passes
were retained.

## Constructor reflection profile audit

The pinned corpus still contains 103,454 variants. The revised AOT profile
contains 91,678 variants, including 64 variants that inspect async or
generator functions or their intrinsics without evaluating runtime-created
source. The profile excludes 538 runtime-source variants and continues to
inventory 11,238 Annex B, Intl, staging, and harness variants. These are
selection counts from the pinned metadata. An execution report for the revised
profile is pending.

## Full native-harness baseline

The historical compiler snapshot completed all 103,454 scheduled variants
using the pinned Test262 revision and the native harness. It used the
profile before the constructor reflection audit above.

| Result | Variants |
| --- | ---: |
| Passed expected parse rejection | 8,672 |
| Passed expected resolution rejection | 23 |
| Passed by running a native executable | 5,037 |
| Unsupported lowering | 73,367 |
| Unsupported standalone module loader contract | 30 |
| Failed | 4,449 |
| Skipped | 11,840 |
| Runtime timeout | 2 |
| Build infrastructure error | 34 |

The historical profile passed **13,732 of 91,614 variants (14.989%)**.
The 4,449 failures include 4,055 unexpected process failures, 371 unexpected
parse diagnostics, 13 async failure signals, and 10 unexpected resolution
diagnostics. Both timeouts were variants of
`built-ins/Array/S15.4_A1.1_T10.js`, which writes power-of-two indices up to
the array-index limit. The infrastructure errors were in large Unicode
identifier cases. Diagnostics report 32 Cargo failures with an LLVM DWARF
stack overflow and two stack overflows in the shipment process.

Use the command in [the implementation plan](../../docs/issue-26-plan.md)
with the branch compiler to measure the revised profile. The compiler
SHA-256 for this historical run was
`d25c595bc09a28aa2497d44561fc71f89d26a3c25cbbe1a4ebd3f469a0525bb8`.

## Native delete

The first native-harness run of `language/expressions/delete/*` passed 43 of
103 variants, including 41 native executions. It reported 54 unsupported
variants and six failures. Five failures occurred during named array
property assignment before the delete expression. The other was the strict
deletion of the global `NaN` property. That case passed on a targeted rerun
after representing the three constant properties on the global object.
All five named-array variants passed a targeted native rerun after adding
named property storage to arrays. The specialized and general direct compiler
outputs also matched Node for named property lookup, deletion, enumeration,
numeric-looking names, and a locally overridden `push`.

## Array length writes

The native harness passed 8 of 12 variants selected by
`built-ins/Array/length/S15.4.5.1_*`, with 4 unsupported and no runtime
failures. The unsupported variants use Number constructor properties or
boxed Boolean and Number values. Node comparisons in specialized and
general modes cover shrinking, hole creation, inherited elements, and
object coercion that mutates the target during assignment.

After wiring native Number and Boolean construction, boxed coercion, and
Number's constant properties, the same selection passed all 12 variants.
The direct specialized and general fixtures and a FerricVM eval fixture
also matched Node for the constructor behavior they exercise.

## Object construction and primitive boxing

The native selection `built-ins/Boolean/S15.6.[12].1_*` moved from 16
passes and four unsupported variants to 20 passes after adding ordinary
Object construction. The newly passing tests call `Object` or `new Object`
as part of Boolean conversion. Specialized and general fixtures matched
Node on primitive prototype identity, constructor aliases, and overridden
conversion. A FerricVM fixture also matched Node for boxing and prototype
lookup.

## Numeric predicates and runner build cost

The first native run across `built-ins/Number/is*/*.js` passed 28 of 68
variants with no runtime failures. The remaining cases require unsupported
argument types or reflection helpers. The specialized and general predicates
fixture matched Node for primitive and boxed inputs, non-finite values,
negative zero, and the safe-integer boundaries.

The Cargo build-profile comparison passed the same eight Boolean variants
with either configuration. In four fresh builds of one small Object program,
the two builds with debug and incremental data consumed 3.23 and 4.06 CPU
seconds. With both disabled they consumed 1.70 and 2.24 CPU seconds and
produced the same output. This measures build cost for that example.

The focused default/null/undefined Object construction selection
`built-ins/Object/S15.2.[12].1_A1_T*.js` passed all 20 variants with
`Object.prototype.toLocaleString` dispatching to the receiver's `toString`.
A differential fixture also exercised a receiver with an overridden method.

## Own property reflection

The native runtime now exposes data descriptors, own property names, and
`propertyIsEnumerable`. The Node comparison covers existing properties
with value `undefined`, missing and inherited properties, sparse arrays,
string indices, built-in metadata, rejected writes, and configurable
metadata deletion. It passed in both specialized and general native modes.
The first 30-variant Test262 selection for descriptor reflection passed 16
variants. The remaining 14 exercised `Object.defineProperty` or
`JSON.parse`, which are still missing.

## Data property definition

Ordinary data descriptors passed all 12 variants in the focused
`built-ins/Object/defineProperty/15.2.3.6-4-[245789].js` selection. The
broader definition and reflection selection passed 18 of 36, with
accessor descriptors and extensibility support still missing. Fixtures
matched Node in both native modes and FerricVM for the cases they exercise.
They cover descriptor defaults, redefinition, signed zero and NaN,
inherited read-only properties, literal initialization, and computed-key
evaluation order in native code.

## Ordinary object integrity

The focused integrity selection passed all eight variants, including
the previously failing attempt to define a new property after
`Object.preventExtensions`. A broader initial selection passed 18 of 38
variants. The remaining variants exercise accessor descriptors, reflection
helpers, or unsupported built-ins. The differential fixture passed in
specialized and general native modes for ordinary objects and functions.
Array and Promise integrity transitions remain unsupported.

## Ordinary accessor properties

The combined definition, reflection, and freezing selection passed 36 of
38 variants. The remaining two use unsupported loose equality. The 16
previously failing accessor variants passed on a focused rerun. The
differential fixtures cover receiver identity, getter exceptions,
non-configurable redefinition, inherited accessors on non-extensible
objects, array holes, and the legacy prototype accessor. A FerricVM
fixture also passed using native callbacks from evaluated code.

## Loose equality

With shared native and FerricVM loose equality, the combined Object
definition, reflection, and freezing selection passed all 38 variants.
The eight-file legacy equality selection passed 6 of 15 variants, with
9 unsupported lowering cases and zero runtime failures. Native
differential tests cover primitive coercion, identity, callback exceptions,
and array conversion, including nested and cyclic arrays. The AOT
integration script and the FerricVM equality fixture also passed.

The legacy equality selection improved to 13 of 15 variants after adding
native global identifier resolution. The remaining two variants call
`eval` to test whitespace around the operator. The native fixture matched
Node in both modes for unbound reads, implicit globals, strict writes,
`typeof`, and deletion.

## Native JSON parsing and serialization

The 18-variant JSON number grammar, duplicate prototype key, and function
descriptor selection passed. A separate 12-variant selection covering
boxed string and number coercion, replacer behavior, duplicate prototype
keys, and function reflection also passed. The broader raw JSON selection
passed six of 32 variants. Two cases reached missing
`Object.getOwnPropertySymbols`, and 24 stopped during lowering.
The native JSON fixture matched Node in both modes for grammar, UTF-16,
reviver source text, raw JSON, replacers, and pretty printing. A FerricVM
fixture also matched Node for parsing.

The first full JSON.parse selection passed 88 of 156 variants, including
the related descriptor test. Sixty-two variants stopped during lowering.
All six runtime failures involved array element descriptors used in a
reviver. After adding indexed data and accessor descriptors, all six
passed in a targeted rerun. The array fixture also matched Node in both
native modes for partial shrinking, read-only length, sealing, and freezing.

## Sparse arrays

The five-file Array length and non-extensible index selection passed all
eight executed variants. The differential fixture exercises the maximum
array length, named keys beyond the array-index range, descriptor
enumeration, shrinkage, and callbacks that add properties during iteration.
A standalone maximum-length check also verified inherited elements,
forEach, map, slice, indexOf, and includes in both native modes. Each local
run finished in under 0.02 seconds with approximately 3 MiB peak RSS.

## Bulk object operations

The 52-variant selection covering object enumeration, assignment, and
descriptor operations passed 20 native executions. The other 32 variants
stopped during lowering. The fixture matched Node in both native modes,
including when a getter deletes or hides a later property, an existing
setter receives a value on a non-extensible target, and an invalid
descriptor prevents applying earlier descriptors.

## Broad native AOT ECMAScript conformance (`feat/ecmascript-native-aot-26`)

Subsystem sweeps against Test262 revision `d13898713a32f2078d86b3248e03c3dd5bd8fbcd`
with `--native-harness` (excluding `annexB` and `intl402`):

- **100.0% subsystems**: `built-ins/Temporal/*` (`9,252 / 9,252`),
  `built-ins/Math/*` (`654 / 654`), `built-ins/JSON/*` (`332 / 332`),
  `built-ins/Error/*` (`186 / 186`), `built-ins/Date/*` (`1,220 / 1,220`),
  `built-ins/ArrayBuffer/*` (`442 / 442`), `built-ins/SharedArrayBuffer/*` (`208 / 208`),
  `built-ins/DisposableStack/*` (`186 / 186`), `built-ins/AsyncDisposableStack/*` (`208 / 208`),
  `built-ins/WeakRef/*` (`58 / 58`), `built-ins/WeakSet/*` (`170 / 170`),
  `built-ins/Array/fromAsync/*` (`186 / 186`), `built-ins/encodeURI*`,
  `built-ins/isFinite/*`, `built-ins/isNaN/*`, `built-ins/parseFloat/*`,
  `built-ins/TypedArray/prototype/{copyWithin,subarray}/*`,
  `built-ins/String/prototype/{codePointAt,localeCompare,matchAll}/*`,
  `language/computed-property-names/class/*` (`58 / 58`), and
  `language/statements/for-await-of/*`.
- **High-coverage subsystems**: `built-ins/WeakMap/*` (`279 / 281`, 0 failures),
  `built-ins/String/*` (`98.0%`), `built-ins/TypedArrayConstructors/*` (`97.1%`),
  `built-ins/RegExp/*` (`97.1%`), `built-ins/Promise/*` (`97.0%`),
  `built-ins/Map/*` (`96.5%`), `built-ins/DataView/*` (`96.4%`),
  `built-ins/Number/*` (`95.9%`), `built-ins/Set/*` (`94.2%`),
  `built-ins/Proxy/*` (`92.1%`), `language/expressions/assignment/*` (`96.8%`),
  `language/expressions/compound-assignment/*` (`96.3%`, 0 failures),
  `language/expressions/logical-assignment/*` (`95.7%`),
  `language/expressions/class/*` (`95.7%`), `language/statements/class/*` (`95.2%`),
  `language/statements/for-of/*` (`95.4%`).
- **Remaining profile boundaries**: multi-agent `$262.agent` worker tests in
  `built-ins/Atomics/{wait,waitAsync,notify}`, legacy `new Function(...)` tests
  outside `built-ins/Function/constructor/`, and Stage 3/4 syntax (`decorators`,
  `import.defer`, `import.source`) rejected by `boa_parser 0.22.0`.

## v0.1.1 focused spot check

The released compiler at `47ffc71` (SHA-256
`37cb6d489fd79854b87781fdfb95192d4f4bdefd367b1e2b49025cba425e44aa`)
ran a focused native-harness selection on Linux x86-64 with Rust 1.98.1.
The selection uses the same pinned Test262 revision as the historical runs.

| Selection | Outcome |
| --- | --- |
| Top-level await, construction and rejection | 3 native passes, including one expected runtime exception, and 1 expected parse rejection |
| Promise.all, resolve element length and array setter isolation | 4 native passes |
| Atomics.wait, agent index coercion and value mismatch | 4 runtime failures in fixtures that require `$262.agent` |

The two worker fixtures fail when accessing the missing Test262 agent
host API. These failures are evidence of a host gap. This handpicked
selection provides no whole-profile pass rate.

```sh
python3 tests/conformance/test262.py /tmp/ferricjs-test262 \
  --shipment /path/to/shipment --compiler-revision 47ffc71 --native-harness \
  --match 'language/module-code/top-level-await/await-expr-new-expr.js' \
  --match 'language/module-code/top-level-await/await-expr-reject-throws.js' \
  --match 'language/module-code/top-level-await/module-import-rejection.js' \
  --match 'language/module-code/top-level-await/no-operand.js' \
  --match 'built-ins/Promise/all/resolve-element-function-length.js' \
  --match 'built-ins/Promise/all/does-not-invoke-array-setters.js' \
  --match 'built-ins/Atomics/wait/symbol-for-index-throws-agent.js' \
  --match 'built-ins/Atomics/wait/value-not-equal.js' \
  --json /tmp/ferricjs-v011-focused-test262.json
```

## v0.1.1 full native-harness baseline

The published Linux compiler at `47ffc71` completed the pinned Test262
revision `d13898713a32f2078d86b3248e03c3dd5bd8fbcd`. The compiler SHA-256
is `37cb6d489fd79854b87781fdfb95192d4f4bdefd367b1e2b49025cba425e44aa`.
The full selection used `--native-harness --jobs 2` on Linux x86-64,
glibc 2.39, with Rust 1.98.1 and build/run budgets of 120/10 seconds.
The completed run took 39 hours, 4 minutes, 15 seconds. The
[compressed JSON report](v0.1.1-full-report.json.gz) includes every result.

| Outcome | Variants |
| --- | ---: |
| Passed | 87,879 |
| Unsupported | 1,836 |
| Failed | 1,955 |
| Skipped | 11,776 |
| Runtime timeout | 4 |
| Rust build error | 4 |
| Total across 53,849 files | 103,454 |

Within the strict AOT profile, 87,879 of 91,678 variants passed (95.856%).
Of 80,762 executions, 79,184 passed, including 46 expected runtime
exceptions. The other passes were 8,672 expected parse rejections and
23 expected resolution rejections.

Direct lowering accounted for 1,806 unsupported variants and standalone
module loader contracts for 30. Skips included 538 runtime-source variants
and 11,238 Annex B, Intl, staging, and harness variants. Failures included
1,443 unexpected process outcomes, 371 parse diagnostics, 124 async failure
signals, 10 resolution diagnostics, four missing async completion signals,
and three unexpected runtime outcomes.

The runner exited 1 because of the four URI timeouts and four Rust build
errors. A minimal top-level `using` module also reproduced the missing
`_using_scope` error on the native CLI integration compiler.

- [#65](https://github.com/SujalChoudhari/FerricJS/issues/65) tracks the missing Test262 worker host.
- [#66](https://github.com/SujalChoudhari/FerricJS/issues/66) tracks invalid Rust for top-level module `using`.
- [#67](https://github.com/SujalChoudhari/FerricJS/issues/67) tracks valid `await using` declarations rejected during parsing.
- [#68](https://github.com/SujalChoudhari/FerricJS/issues/68) tracks computed dynamic imports that miss bundled fixtures.
- [#69](https://github.com/SujalChoudhari/FerricJS/issues/69) tracks the URI timeouts.
- [#70](https://github.com/SujalChoudhari/FerricJS/issues/70) tracks the edition and host-profile audit for decorators, deferred imports, and ShadowRealm.
