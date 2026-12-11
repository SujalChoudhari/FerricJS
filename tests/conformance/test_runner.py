from pathlib import Path
from types import SimpleNamespace
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from test262 import Case, Result, cases_for, incomplete_profile, outside_profile, run_case, summarize


class Test262RunnerTests(unittest.TestCase):
    def test_source_variants(self):
        self.assertEqual(
            [case.variant for case in cases_for("language/test.js", "/*---\n---*/")],
            ["sloppy", "strict"],
        )
        for flags, variant in [
            ("onlyStrict", "strict"), ("noStrict", "sloppy"),
            ("raw", "raw"), ("module", "module"), ("raw, module", "raw-module"),
        ]:
            (case,) = cases_for("language/test.js", f"/*---\nflags: [{flags}]\n---*/")
            self.assertEqual(case.variant, variant)

    def test_phase_and_error_type_must_match(self):
        args = SimpleNamespace(shipment="shipment", build_timeout=1)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "language").mkdir()
            (root / "language/test.js").write_text("let = ;", encoding="utf-8")
            (case,) = cases_for(
                "language/test.js",
                "/*---\nflags: [onlyStrict]\nnegative: {phase: parse, type: SyntaxError}\n---*/",
            )

            def rejected(argv, **options):
                self.assertEqual(argv[1], "emit-rust")
                self.assertTrue(argv[2].read_bytes().startswith(b'"use strict";\n'))
                return subprocess.CompletedProcess(
                    argv, 1, "", f"shipment: {argv[2]}: Boa parse error: SyntaxError: test"
                )

            with patch("test262.invoke", side_effect=rejected):
                self.assertEqual(run_case(case, root, args, {}).status, "passed")
            with patch("test262.invoke", return_value=subprocess.CompletedProcess([], 1, "", "oops")):
                self.assertEqual(run_case(case, root, args, {}).status, "infrastructure_error")

    def test_raw_binary_execution_checks_execution_mode(self):
        args = SimpleNamespace(shipment="shipment", build_timeout=1, run_timeout=1)
        case = Case("language/test.js", "raw", (), (), True, None, None)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "language").mkdir()
            original = b"// raw source\r\n"
            (root / "language/test.js").write_bytes(original)

            def invoke(argv, **options):
                if len(argv) == 1:
                    self.assertEqual(options["env"]["PATH"], "")
                    return subprocess.CompletedProcess(argv, 0, "Test262:AsyncTestComplete\n", "")
                self.assertIn("--aot-only", argv)
                self.assertEqual(argv[2].read_bytes(), original)
                self.assertEqual(Path(options["env"]["CARGO_TARGET_DIR"]), argv[2].parent / "target")
                self.assertEqual(options["env"]["CARGO_PROFILE_DEV_DEBUG"], "0")
                self.assertEqual(options["env"]["CARGO_INCREMENTAL"], "0")
                argv[4].touch()
                return subprocess.CompletedProcess(argv, 0, "Built (direct Rust compilation)", "")

            with patch("test262.invoke", side_effect=invoke):
                result = run_case(case, root, args, {})
            self.assertEqual(result.status, "passed")
            self.assertTrue(result.executed)

            fallback = subprocess.CompletedProcess([], 0, "Built (embedded Boa runtime)", "")
            with patch("test262.invoke", return_value=fallback):
                result = run_case(case, root, args, {})
            self.assertEqual(result.status, "infrastructure_error")
            self.assertFalse(result.executed)

    def test_native_harness_stages_separate_scripts_in_order(self):
        case = Case("language/test.js", "strict", (), ("helper.js", "assert.js"), True, None, None)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "language").mkdir()
            harness = root / "harness"
            source = b"// test source\n"
            (root / "language/test.js").write_bytes(source)
            args = SimpleNamespace(shipment="shipment", build_timeout=1, run_timeout=1,
                                   native_harness=True, harness=harness)

            def invoke(argv, **options):
                if len(argv) == 1:
                    return subprocess.CompletedProcess(argv, 0, "Test262:AsyncTestComplete\n", "")
                self.assertEqual(argv[2].read_bytes(), b'"use strict";\n' + source)
                self.assertEqual(argv[6::2], ["--test-script"] * 4)
                self.assertEqual(argv[7::2], [harness / name for name in (
                    "assert.js", "sta.js", "doneprintHandle.js", "helper.js",
                )])
                argv[4].touch()
                return subprocess.CompletedProcess(argv, 0, "Built (direct Rust compilation)", "")

            with patch("test262.invoke", side_effect=invoke):
                self.assertEqual(run_case(case, root, args, {}).status, "passed")

    def test_runtime_negative_requires_typed_uncaught_exception(self):
        case = Case("language/test.js", "strict", (), (), False, "runtime", "TypeError")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "language").mkdir()
            (root / "language/test.js").write_text("throw 'TypeError';", encoding="utf-8")
            args = SimpleNamespace(shipment="shipment", build_timeout=1, run_timeout=1,
                                   native_harness=True, harness=root / "harness")
            for code, stderr, status in [
                (1, 'FerricJS:UncaughtConstructor:"TypeError"\n', "passed"),
                (1, 'FerricJS:UncaughtConstructor:"ReferenceError"\n', "failed"),
                (1, "TypeError\n", "failed"),
                (1, 'FerricJS:UncaughtConstructor:null\nFerricJS:UncaughtConstructor:"TypeError"\n',
                 "failed"),
                (0, "", "failed"),
            ]:
                with self.subTest(code=code, stderr=stderr):
                    def invoke(argv, **options):
                        if len(argv) == 1:
                            return subprocess.CompletedProcess(argv, code, "", stderr)
                        argv[4].touch()
                        return subprocess.CompletedProcess(argv, 0, "Built (direct Rust compilation)", "")

                    with patch("test262.invoke", side_effect=invoke):
                        result = run_case(case, root, args, {})
                    self.assertEqual(result.status, status)
                    self.assertTrue(result.executed)

    def test_module_resolution_stages_source_and_fixtures(self):
        args = SimpleNamespace(shipment="shipment", build_timeout=1)
        case = Case("language/entry.js", "module", (), (), False, "resolution", "SyntaxError")
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fixture = root / "language"
            fixture.mkdir()
            (fixture / "entry.js").write_text(
                'import {missing} from "./dep_FIXTURE.js";', encoding="utf-8"
            )
            (fixture / "dep_FIXTURE.js").write_text("export const present = 1;", encoding="utf-8")

            def rejected(argv, **options):
                entry = argv[2]
                self.assertEqual(argv[1], "emit-rust")
                self.assertEqual(entry.resolve().name, "entry.js")
                self.assertTrue((entry.parent / "dep_FIXTURE.js").is_file())
                return subprocess.CompletedProcess(
                    argv, 1, "", f"shipment: {entry}: Boa module loading error: SyntaxError: missing"
                )

            with patch("test262.invoke", side_effect=rejected):
                result = run_case(case, root, args, {})
            self.assertEqual(result.status, "passed")
            self.assertFalse(result.executed)

    def test_completion_gate_accepts_only_documented_skips(self):
        core = Case("language/test.js", "strict", (), (), False, None, None)
        deferred = Case("language/eval-code/test.js", "strict", (), (), False, None, None)
        self.assertEqual(incomplete_profile([Result(core, "passed"), Result(deferred, "skipped")]), {})
        summary = summarize([Result(core, "skipped"), Result(deferred, "skipped")])
        self.assertEqual(summary["aot_profile_variants"], 1)
        self.assertEqual(summary["aot_pass_rate_percent"], 0)
        for status in ("skipped", "unsupported", "failed", "timeout", "infrastructure_error"):
            with self.subTest(status=status):
                self.assertEqual(incomplete_profile([Result(core, status)]), {status: 1})

    def test_blocked_cases_stay_visible(self):
        metadata = "/*---\nflags: [module, async]\nincludes: [compareArray.js]\n---*/"
        (module,) = cases_for("language/module-code/test.js", metadata)
        (deferred,) = cases_for("language/eval-code/test.js", metadata)
        root = Path(".")
        results = [run_case(case, root, None, {}) for case in (module, deferred)]
        self.assertEqual([result.status for result in results], ["unsupported", "skipped"])
        self.assertEqual(module.includes, ("compareArray.js",))
        summary = summarize(results)
        self.assertEqual(summary["aot_profile_variants"], 1)
        self.assertEqual(summary["core_selected_variants"], 2)
        self.assertEqual(summary["selected_variants"], sum(summary["counts"].values()))

    def test_constructor_reflection_remains_in_aot_profile(self):
        for path in (
            "built-ins/AsyncFunction/instance-length.js",
            "built-ins/GeneratorFunction/prototype/constructor.js",
            "built-ins/AsyncGeneratorFunction/name.js",
        ):
            case = Case(path, "strict", (), (), False, None, None)
            self.assertEqual(outside_profile(case), "")
        for path in (
            "built-ins/AsyncFunction/AsyncFunction-construct.js",
            "built-ins/GeneratorFunction/instance-length.js",
            "built-ins/AsyncGeneratorFunction/instance-await-expr-in-param.js",
        ):
            case = Case(path, "strict", (), (), False, None, None)
            self.assertEqual(outside_profile(case), "runtime-created source is deferred")
            parse_case = Case(path, "strict", (), (), False, "parse", "SyntaxError")
            self.assertEqual(outside_profile(parse_case), "")


if __name__ == "__main__":
    unittest.main()
