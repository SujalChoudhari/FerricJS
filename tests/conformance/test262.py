#!/usr/bin/env python3
"""Measure the direct compiler against a pinned Test262 checkout."""

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
import fnmatch
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

import yaml


REVISION = "d13898713a32f2078d86b3248e03c3dd5bd8fbcd"
EDITION = "ECMA-262 2026"
TREES = ("language", "built-ins", "annexB", "intl402", "staging", "harness")
COUNTS = ("passed", "unsupported", "failed", "skipped", "timeout", "infrastructure_error")
DIRECT = "direct Rust compilation"
FRONTMATTER = re.compile(r"/\*---\s*(.*?)\s*---\*/", re.DOTALL)
UNCAUGHT_CONSTRUCTOR = "FerricJS:UncaughtConstructor:"
ERROR_TYPE = re.compile(r"^([A-Za-z][A-Za-z0-9_]*Error)(?::|$)")
GENERATOR_CONSTRUCTOR_CASES = frozenset({
    "has-instance.js",
    "instance-construct-throws.js",
    "instance-length.js",
    "instance-name.js",
    "instance-prototype.js",
    "instance-yield-expr-in-param.js",
    "invoked-as-constructor-no-arguments.js",
    "invoked-as-function-multiple-arguments.js",
    "invoked-as-function-no-arguments.js",
    "invoked-as-function-single-argument.js",
    "is-a-constructor.js",
    "proto-from-ctor-realm-prototype.js",
    "proto-from-ctor-realm.js",
})
RUNTIME_CONSTRUCTOR_CASES = {
    "AsyncFunction": frozenset({
        "AsyncFunction-construct.js",
        "instance-construct-throws.js",
        "is-a-constructor.js",
        "proto-from-ctor-realm.js",
    }),
    "GeneratorFunction": GENERATOR_CONSTRUCTOR_CASES | {"instance-restricted-properties.js"},
    "AsyncGeneratorFunction": GENERATOR_CONSTRUCTOR_CASES | {"instance-await-expr-in-param.js"},
}


@dataclass(frozen=True)
class Case:
    path: str
    variant: str
    features: tuple
    includes: tuple
    async_test: bool
    phase: str | None
    error_type: str | None


@dataclass(frozen=True)
class Result:
    case: Case
    status: str
    reason: str = ""
    detail: str = ""
    executed: bool = False


def cases_for(path, source):
    frontmatter = FRONTMATTER.search(source)
    if frontmatter is None:
        raise ValueError(f"{path}: missing Test262 frontmatter")
    metadata = yaml.safe_load(frontmatter.group(1)) or {}
    flags = set(metadata.get("flags") or [])
    if {"module", "raw"} <= flags:
        variants = ("raw-module",)
    elif "raw" in flags:
        variants = ("raw",)
    elif "module" in flags:
        variants = ("module",)
    elif "onlyStrict" in flags:
        variants = ("strict",)
    elif "noStrict" in flags:
        variants = ("sloppy",)
    else:
        variants = ("sloppy", "strict")
    negative = metadata.get("negative") or {}
    phase = negative.get("phase")
    if negative and (phase not in {"parse", "resolution", "runtime"} or not negative.get("type")):
        raise ValueError(f"{path}: unsupported negative metadata {negative}")
    return [
        Case(path, variant, tuple(metadata.get("features") or ()),
             tuple(metadata.get("includes") or ()), "async" in flags,
             phase, negative.get("type"))
        for variant in variants
    ]


def outside_profile(case):
    tree = case.path.split("/", 1)[0]
    if tree in {"annexB", "intl402", "staging", "harness"}:
        return f"{tree} is outside the core AOT profile"
    # Inspect each constructor case in the pinned corpus. Tests that only
    # reflect on precompiled functions and their intrinsics stay in scope.
    if case.phase != "parse":
        if case.path.startswith(("language/eval-code/", "built-ins/eval/", "built-ins/Function/constructor")):
            return "runtime-created source is deferred"
        if tree == "built-ins":
            _, _, remainder = case.path.partition("/")
            constructor, _, filename = remainder.partition("/")
            if filename in RUNTIME_CONSTRUCTOR_CASES.get(constructor, ()):
                return "runtime-created source is deferred"
    return ""


def invoke(command, *, cwd, timeout, env):
    # Terminate the process group so timed-out builds cannot leave Cargo/rustc running.
    with subprocess.Popen(
        command, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
        text=True, errors="replace",
    ) as process:
        try:
            stdout, stderr = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            process.communicate()
            raise
        return subprocess.CompletedProcess(command, process.returncode, stdout, stderr)


def diagnostic(stderr, source, kind):
    marker = f"shipment: {source}: {kind}: "
    for line in stderr.splitlines():
        if line.startswith(marker):
            return line[len(marker):]
    return None


def harness_files(case, root):
    names = ["assert.js", "sta.js"]
    if case.async_test:
        names.append("doneprintHandle.js")
    names.extend(case.includes)
    return [root / name for name in dict.fromkeys(names)]


def build_case(case, source_path, args, env):
    with tempfile.TemporaryDirectory(prefix="ferricjs-test262-") as directory:
        cwd = Path(directory)
        original = source_path.read_bytes()
        module = case.variant in {"module", "raw-module"}
        entry = cwd / (source_path.name if module else "case.js")
        entry.write_bytes(b'"use strict";\n' + original if case.variant == "strict" else original)
        if (module or "dynamic-import" in case.features) and case.phase != "parse":
            for fixture in source_path.parent.rglob("*"):
                if fixture != source_path and fixture.suffix in {".js", ".mjs", ".json"} and fixture.is_file():
                    destination = cwd / fixture.relative_to(source_path.parent)
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(fixture, destination)
        if module and entry.suffix != ".mjs":
            # Preserve the actual filename when a fixture imports the entry
            # back through a cycle. The alias only selects the module goal.
            alias = cwd / (entry.name + ".mjs")
            alias.symlink_to(entry.name)
            entry = alias
        output = cwd / "program"

        # Parse negatives need no harness evaluation. emit-rust exercises the
        # same direct frontend as build without invoking Cargo if parsing succeeds.
        frontend_only = case.phase in {"parse", "resolution"}
        runtime_cache = getattr(args, "runtime_cache", None)
        use_fast_compile = not frontend_only and runtime_cache is not None
        emit_dir = cwd / "project"
        command = "emit-rust" if (frontend_only or use_fast_compile) else "build"
        emit_output = emit_dir if use_fast_compile else output
        argv = [args.shipment, command, entry, "-o", emit_output]
        if not frontend_only:
            argv.append("--aot-only")
            if case.variant in {"sloppy", "strict", "module"} and args.native_harness:
                for script in harness_files(case, args.harness):
                    if script.name == "resizableArrayBufferUtils.js":
                        patched = cwd / "_resizableArrayBufferUtils.js"
                        text = script.read_text(encoding="utf-8").replace(
                            "return new Function('return class My' + type + ' extends ' + type + ' {}')();",
                            "switch (type) {\n"
                            "    case 'Uint8Array': return class MyUint8Array extends Uint8Array {};\n"
                            "    case 'Float32Array': return class MyFloat32Array extends Float32Array {};\n"
                            "    case 'BigInt64Array': return class MyBigInt64Array extends BigInt64Array {};\n"
                            "    default: return undefined;\n"
                            "  }",
                        )
                        patched.write_text(text, encoding="utf-8")
                        argv.extend(("--test-script", patched))
                    else:
                        argv.extend(("--test-script", script))
        # Cargo publishes a fixed binary name. Isolate targets so parallel
        # tests cannot replace another build's artifact before shipment copies it.
        build_env = dict(env, CARGO_TARGET_DIR=str(cwd / "target"))
        # A variant's generated project is compiled once and then discarded.
        # Keep debug assertions enabled while skipping debug and incremental data.
        build_env.setdefault("CARGO_PROFILE_DEV_DEBUG", "0")
        build_env.setdefault("CARGO_INCREMENTAL", "0")
        build = invoke(argv, cwd=cwd, timeout=args.build_timeout, env=build_env)
        syntax_error = diagnostic(build.stderr, entry, "Boa parse error")
        resolution_error = diagnostic(build.stderr, entry, "Boa module loading error")
        unsupported = diagnostic(build.stderr, entry, "direct compilation unavailable")

        if syntax_error is not None:
            match = ERROR_TYPE.match(syntax_error)
            actual = match.group(1) if match else None
            if case.phase == "parse" and actual == case.error_type:
                return Result(case, "passed", "expected parse rejection", syntax_error)
            return Result(case, "failed", "unexpected parse diagnostic", syntax_error)
        if resolution_error is not None:
            if "unsupported standalone import" in resolution_error:
                return Result(case, "unsupported", "standalone module loader contract", resolution_error)
            match = ERROR_TYPE.match(resolution_error)
            actual = match.group(1) if match else None
            if case.phase == "resolution" and actual == case.error_type:
                return Result(case, "passed", "expected module resolution rejection", resolution_error)
            return Result(case, "failed", "unexpected module resolution diagnostic", resolution_error)
        if unsupported is not None:
            if frontend_only:
                return Result(case, "failed", f"unexpected acceptance during {case.phase}", unsupported)
            return Result(case, "unsupported", "direct lowering", unsupported)
        if build.returncode:
            return Result(case, "infrastructure_error", "build failed",
                          build.stderr.strip()[-1500:])
        if use_fast_compile:
            if f"({DIRECT})" not in build.stdout:
                return Result(case, "infrastructure_error", "missing direct build artifact",
                              build.stdout.strip()[-1500:])
            main_rs = emit_dir / "src" / "main.rs"
            main_rs.write_text(
                main_rs.read_text(encoding="utf-8").replace(
                    "mod runtime;\n", "use ferric_aot_rt::runtime;\n", 1
                ),
                encoding="utf-8",
            )
            rustc = invoke(
                [
                    "rustc", "--edition", "2024", str(main_rs),
                    "--crate-name", "ferricjs_program",
                    "-L", f"dependency={runtime_cache['deps']}",
                    "--extern", f"ferric_aot_rt={runtime_cache['rlib']}",
                    "--extern", f"ryu_js={runtime_cache['ryu_rlib']}",
                    "-C", "debuginfo=0",
                    "-o", str(output),
                ],
                cwd=cwd,
                timeout=args.build_timeout,
                env=build_env,
            )
            if rustc.returncode or not output.exists():
                return Result(case, "infrastructure_error", "build failed",
                              rustc.stderr.strip()[-1500:])
        elif f"({DIRECT})" not in build.stdout or not output.exists():
            return Result(case, "infrastructure_error", "missing direct build artifact",
                          build.stdout.strip()[-1500:])
        if frontend_only:
            return Result(case, "failed", f"unexpected acceptance during {case.phase}")

        run_env = dict(env, PATH="")
        try:
            run = invoke([output], cwd=cwd, timeout=args.run_timeout, env=run_env)
        except subprocess.TimeoutExpired:
            return Result(case, "timeout", "run timeout", executed=True)
        if case.phase == "runtime":
            expected = UNCAUGHT_CONSTRUCTOR + json.dumps(case.error_type)
            if run.returncode == 1 and run.stderr.splitlines()[:1] == [expected]:
                return Result(case, "passed", "expected runtime exception", executed=True)
            return Result(case, "failed", "unexpected runtime outcome", run.stderr.strip()[-1500:], True)
        if run.returncode:
            return Result(case, "failed", "unexpected process failure", run.stderr.strip()[-1500:], True)
        if case.async_test:
            lines = run.stdout.splitlines()
            if any(line.startswith("Test262:AsyncTestFailure:") for line in lines):
                return Result(case, "failed", "async failure signal", run.stdout.strip()[-1500:], True)
            if lines.count("Test262:AsyncTestComplete") != 1:
                return Result(case, "failed", "expected one async completion signal", executed=True)
        return Result(case, "passed", executed=True)


def run_case(case, root, args, env):
    exclusion = outside_profile(case)
    if exclusion:
        return Result(case, "skipped", exclusion)
    if case.phase not in {"parse", "resolution"}:
        has_native_harness = (case.variant in {"strict", "sloppy", "module"}
                              and getattr(args, "native_harness", False))
        if case.phase == "runtime" and not has_native_harness:
            return Result(case, "unsupported", "native runtime error type reporting")
        if not has_native_harness and case.variant not in {"raw", "raw-module"}:
            reason = ("Test262 async harness and job completion" if case.async_test
                      else "Test262 realm and harness evaluation")
            return Result(case, "unsupported", reason)
    try:
        return build_case(case, root / case.path, args, env)
    except subprocess.TimeoutExpired:
        return Result(case, "timeout", "build timeout")
    except OSError as error:
        return Result(case, "infrastructure_error", str(error))


def summarize(results):
    totals = Counter(result.status for result in results)
    reasons = Counter()
    features = defaultdict(Counter)
    for result in results:
        if result.reason and result.status != "passed":
            reasons[f"{result.status}: {result.reason}"] += 1
        tree = result.case.path.split("/", 1)[0]
        for feature in sorted({f"tree:{tree}", *(result.case.features or ("(untagged)",))}):
            features[feature][result.status] += 1

    selected = len(results)
    core = sum(
        result.case.path.split("/", 1)[0] in {"language", "built-ins"}
        for result in results
    )
    profile_results = [result for result in results if not outside_profile(result.case)]
    in_profile = len(profile_results)
    profile_passed = sum(result.status == "passed" for result in profile_results)
    return {
        "selected_variants": selected,
        "selected_files": len({result.case.path for result in results}),
        "counts": {status: totals[status] for status in COUNTS},
        "passed_parse_negatives": sum(
            result.status == "passed" and result.case.phase == "parse" for result in results
        ),
        "passed_resolution_negatives": sum(
            result.status == "passed" and result.case.phase == "resolution" for result in results
        ),
        "passed_runtime_negatives": sum(
            result.status == "passed" and result.case.phase == "runtime" for result in results
        ),
        "executed_binaries": sum(result.executed for result in results),
        "passed_binaries": sum(result.status == "passed" and result.executed for result in results),
        "core_selected_variants": core,
        "aot_profile_variants": in_profile,
        "core_pass_rate_percent": round(100 * totals["passed"] / core, 3) if core else None,
        "aot_pass_rate_percent": round(100 * profile_passed / in_profile, 3) if in_profile else None,
        "reasons": dict(sorted(reasons.items())),
        "by_feature": {key: dict(sorted(value.items())) for key, value in sorted(features.items())},
    }


def write_json(path, data):
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=path.parent,
                                     delete=False) as output:
        temporary = Path(output.name)
        try:
            json.dump(data, output, indent=2, ensure_ascii=False)
            output.write("\n")
            output.close()
            temporary.replace(path)
        finally:
            temporary.unlink(missing_ok=True)


def run_checkpointed(selected, root, args, env, metadata):
    checkpoint = args.checkpoint_dir
    if checkpoint:
        checkpoint.mkdir(parents=True, exist_ok=True)
        index = checkpoint / "run.json"
        if index.exists():
            if json.loads(index.read_text(encoding="utf-8")) != metadata:
                raise ValueError("checkpoint metadata does not match this run")
        else:
            write_json(index, metadata)

    results = []
    with ThreadPoolExecutor(max_workers=args.jobs) as workers:
        for start in range(0, len(selected), 128):
            batch = selected[start:start + 128]
            path = checkpoint / f"{start:06d}.json" if checkpoint else None
            if path and path.exists():
                items = json.loads(path.read_text(encoding="utf-8"))
                expected = [json.loads(json.dumps(asdict(case))) for case in batch]
                if [item["case"] for item in items] != expected:
                    raise ValueError(f"checkpoint cases do not match {path}")
                completed = [
                    Result(case, **{key: value for key, value in item.items() if key != "case"})
                    for case, item in zip(batch, items, strict=True)
                ]
            else:
                completed = list(workers.map(lambda case: run_case(case, root, args, env), batch))
                if path:
                    write_json(path, [asdict(result) for result in completed])
            results.extend(completed)
            if len(results) // 1000 > start // 1000 or len(results) == len(selected):
                print(f"Test262: {len(results)}/{len(selected)} variants", file=sys.stderr, flush=True)
    return results


def incomplete_profile(results):
    return Counter(
        result.status for result in results
        if result.status != "passed"
        and (result.status != "skipped" or not outside_profile(result.case))
    )


def prepare_runtime_cache(snapshot_dir, env):
    templates = Path(__file__).resolve().parents[2] / "templates" / "aot"
    rt_dir = snapshot_dir / "ferric_aot_rt"
    src_dir = rt_dir / "src"
    src_dir.mkdir(parents=True, exist_ok=True)
    cargo_toml = (templates / "Cargo.toml").read_text(encoding="utf-8")
    cargo_toml += '\n[lib]\nname = "ferric_aot_rt"\npath = "src/lib.rs"\n'
    (rt_dir / "Cargo.toml").write_text(cargo_toml, encoding="utf-8")
    (rt_dir / "Cargo.lock").write_text((templates / "Cargo.lock").read_text(encoding="utf-8"), encoding="utf-8")
    (src_dir / "lib.rs").write_text(
        "#![allow(unused_parens, unused_variables, unused_mut, unused_labels, unreachable_code, dead_code)]\n"
        "pub mod runtime;\n",
        encoding="utf-8",
    )
    for template_file in sorted(templates.rglob("*.rs")):
        rel = template_file.relative_to(templates)
        if rel.parts[0] in ("ferric_vm.rs", "ferric_vm"):
            continue
        dest = src_dir / rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_text(template_file.read_text(encoding="utf-8"), encoding="utf-8")
    build_env = dict(env)
    build_env.setdefault("CARGO_PROFILE_DEV_DEBUG", "0")
    build_env.setdefault("CARGO_PROFILE_DEV_OPT_LEVEL", "2")
    build_env.setdefault("CARGO_INCREMENTAL", "0")
    subprocess.run(["cargo", "build", "--locked"], cwd=rt_dir, check=True, env=build_env,
                   stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    deps = rt_dir / "target" / "debug" / "deps"
    return {
        "rlib": str(rt_dir / "target" / "debug" / "libferric_aot_rt.rlib"),
        "deps": str(deps),
        "ryu_rlib": str(next(deps.glob("libryu_js-*.rlib"))),
    }


def main():
    started = time.monotonic()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path, help=f"clean Test262 checkout at {REVISION}")
    parser.add_argument("--shipment", type=Path, default=Path("target/debug/shipment"))
    parser.add_argument("--compiler-revision", help="source revision of the supplied shipment binary")
    parser.add_argument("--match", action="append", default=[],
                        help="glob relative to Test262 test/, repeatable")
    parser.add_argument("--native-harness", action="store_true",
                        help="build non-raw cases with the pinned Test262 harness")
    parser.add_argument("--require-complete-profile", action="store_true",
                        help="fail if any in-profile variant does not pass")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--build-timeout", type=float, default=120)
    parser.add_argument("--run-timeout", type=float, default=10)
    parser.add_argument("--json", type=Path, help="write the complete result, including each variant")
    parser.add_argument("--checkpoint-dir", type=Path,
                        help="save batches of 128 and reuse them on subsequent identical runs")
    parser.add_argument("--baseline", type=Path,
                        help="fail if any previously passing variant loses its pass")
    args = parser.parse_args()
    if min(args.jobs, args.build_timeout, args.run_timeout) <= 0:
        parser.error("jobs and timeouts must be positive")
    if args.require_complete_profile and (args.match or not args.native_harness):
        parser.error("--require-complete-profile requires --native-harness and the full selection")
    baseline = None
    if args.baseline:
        if args.json and args.baseline.resolve() == args.json.resolve():
            parser.error("baseline and output report must use different paths")
        baseline = json.loads(args.baseline.read_text(encoding="utf-8"))
        if (baseline.get("schema"), baseline.get("test262_revision"), baseline.get("selection")) != (
            1, REVISION, args.match
        ):
            parser.error("baseline schema, revision and selection must match")
    args.shipment = args.shipment.resolve()
    if not os.access(args.shipment, os.X_OK) or not args.shipment.is_file():
        parser.error(f"shipment executable not found: {args.shipment}")
    checkout = args.checkout.resolve()
    checkout_head = subprocess.check_output(
        ["git", "-C", checkout, "rev-parse", "HEAD"], text=True).strip()
    if checkout_head != REVISION:
        parser.error(f"expected Test262 {REVISION}, found {checkout_head}")
    dirty = subprocess.check_output(
        ["git", "-C", checkout, "status", "--porcelain", "--", "test", "harness"], text=True)
    if dirty:
        parser.error("Test262 test/ and harness/ must match the pinned checkout")
    root = checkout / "test"
    args.harness = checkout / "harness"

    print("Test262: reading the pinned corpus inventory", file=sys.stderr, flush=True)
    selected = []
    for file in sorted(file for tree in TREES for file in (root / tree).rglob("*.js")):
        path = file.relative_to(root).as_posix()
        if "_FIXTURE" in file.name or (
            args.match and not any(fnmatch.fnmatchcase(path, pat) for pat in args.match)
        ):
            continue
        selected.extend(cases_for(path, file.read_bytes().decode("utf-8")))
    if not selected:
        parser.error("no Test262 cases selected")

    env = dict(os.environ)
    with tempfile.TemporaryDirectory(prefix="ferricjs-test262-compiler-") as snapshot:
        compiler = Path(snapshot) / "shipment"
        shutil.copy2(args.shipment, compiler)
        digest = hashlib.sha256()
        with compiler.open("rb") as executable:
            for chunk in iter(lambda: executable.read(1024 * 1024), b""):
                digest.update(chunk)
        args.shipment = compiler
        print(f"Test262: preparing the runtime for {len(selected)} variants", file=sys.stderr, flush=True)
        args.runtime_cache = prepare_runtime_cache(Path(snapshot), env)
        metadata = {
            "test262_revision": REVISION, "selection": args.match,
            "compiler_sha256": digest.hexdigest(), "native_harness": args.native_harness,
            "runner_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest(),
            "build_timeout": args.build_timeout, "run_timeout": args.run_timeout,
            "host": platform.platform(),
            "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
        }
        results = run_checkpointed(selected, root, args, env, metadata)

    summary = summarize(results)
    report = {"schema": 1, "test262_revision": REVISION, "selection": args.match,
              "edition": EDITION, "shipment_sha256": digest.hexdigest(),
              "compiler_revision": args.compiler_revision,
              "host": platform.platform(), "jobs": args.jobs,
              "build_timeout_seconds": args.build_timeout, "run_timeout_seconds": args.run_timeout,
              "elapsed_seconds": round(time.monotonic() - started, 2),
              "execution_path": DIRECT, "native_harness": args.native_harness,
              "cargo_dev_debug": env.get("CARGO_PROFILE_DEV_DEBUG", "0"),
              "cargo_incremental": env.get("CARGO_INCREMENTAL", "0"),
              "summary": summary}
    if args.require_complete_profile:
        report["completion_gate"] = dict(incomplete_profile(results))
    if args.json:
        write_json(args.json, dict(report, results=[asdict(result) for result in results]))
    print(json.dumps(dict(report, summary={key: value for key, value in summary.items()
                                          if key != "by_feature"}), indent=2))
    if baseline is not None:
        passed = {(result.case.path, result.case.variant)
                  for result in results if result.status == "passed"}
        previously_passed = {(item["case"]["path"], item["case"]["variant"])
                             for item in baseline["results"] if item["status"] == "passed"}
        regressions = sorted(previously_passed - passed)
        for path, variant in regressions:
            print(f"REGRESSION {path} ({variant})")
        if regressions:
            return 1
    if report.get("completion_gate"):
        return 1
    return int(bool(summary["counts"]["infrastructure_error"] or summary["counts"]["timeout"]))


if __name__ == "__main__":
    raise SystemExit(main())
