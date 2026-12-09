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
