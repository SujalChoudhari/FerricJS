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
