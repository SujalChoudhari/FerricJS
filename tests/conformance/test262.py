#!/usr/bin/env python3
"""Measure the direct compiler against a pinned Test262 checkout."""

import argparse
from collections import Counter, defaultdict
from concurrent.futures import ThreadPoolExecutor
from dataclasses import asdict, dataclass
import fnmatch
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import tempfile

import yaml


REVISION = "d13898713a32f2078d86b3248e03c3dd5bd8fbcd"
TREES = ("language", "built-ins", "annexB", "intl402", "staging", "harness")
COUNTS = ("passed", "unsupported", "failed", "skipped", "timeout", "infrastructure_error")
DIRECT = "direct Rust compilation"
FRONTMATTER = re.compile(r"/\*---\s*(.*?)\s*---\*/", re.DOTALL)
ERROR_TYPE = re.compile(r"^([A-Za-z][A-Za-z0-9_]*Error)(?::|$)")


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
    if any(case.path.startswith(path) for path in (
        "language/eval-code/", "built-ins/eval/", "built-ins/Function/constructor",
        "built-ins/AsyncFunction/", "built-ins/GeneratorFunction/",
        "built-ins/AsyncGeneratorFunction/",
    )):
        # Keep grammar-only cases in scope, since parsing them requires no execution.
        if case.phase != "parse":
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


def build_case(case, source_path, args, env):
    with tempfile.TemporaryDirectory(prefix="ferricjs-test262-") as directory:
        cwd = Path(directory)
        entry = cwd / ("case.mjs" if case.variant in {"module", "raw-module"} else "case.js")
        original = source_path.read_bytes()
        entry.write_bytes(b'"use strict";\n' + original if case.variant == "strict" else original)
        output = cwd / "program"

        # Parse negatives need no harness evaluation. emit-rust exercises the
        # same direct frontend as build without invoking Cargo if parsing succeeds.
        parse_only = case.phase == "parse"
        command = "emit-rust" if parse_only else "build"
        argv = [args.shipment, command, entry, "-o", output]
        if not parse_only:
            argv.append("--aot-only")
        # Cargo publishes a fixed binary name. Isolate targets so parallel
        # tests cannot replace another build's artifact before shipment copies it.
        build_env = dict(env, CARGO_TARGET_DIR=str(cwd / "target"))
        build = invoke(argv, cwd=cwd, timeout=args.build_timeout, env=build_env)
        syntax_error = diagnostic(build.stderr, entry, "Boa parse error")
        unsupported = diagnostic(build.stderr, entry, "direct compilation unavailable")

        if syntax_error is not None:
            match = ERROR_TYPE.match(syntax_error)
            actual = match.group(1) if match else None
            if parse_only and actual == case.error_type:
                return Result(case, "passed", "expected parse rejection", syntax_error)
            return Result(case, "failed", "unexpected parse diagnostic", syntax_error)
        if unsupported is not None:
            if parse_only:
                return Result(case, "failed", "parser accepted a parse-negative case", unsupported)
            return Result(case, "unsupported", "direct lowering", unsupported)
        if build.returncode:
            return Result(case, "infrastructure_error", "build failed",
                          build.stderr.strip()[-1500:])
        if f"({DIRECT})" not in build.stdout or not output.exists():
            return Result(case, "infrastructure_error", "missing direct build artifact",
                          build.stdout.strip()[-1500:])
        if parse_only:
            return Result(case, "failed", "parser accepted a parse-negative case")

        run_env = dict(env, PATH="")
        try:
            run = invoke([output], cwd=cwd, timeout=args.run_timeout, env=run_env)
        except subprocess.TimeoutExpired:
            return Result(case, "timeout", "run timeout", executed=True)
        if run.returncode:
            return Result(case, "failed", "unexpected process failure", run.stderr.strip()[-1500:], True)
        if case.async_test and "Test262:AsyncTestComplete" not in run.stdout.splitlines():
            return Result(case, "failed", "missing async completion signal", executed=True)
        if case.async_test and any(
            line.startswith("Test262:AsyncTestFailure:") for line in run.stdout.splitlines()
        ):
            return Result(case, "failed", "async failure signal", run.stdout.strip()[-1500:], True)
        return Result(case, "passed", executed=True)


def run_case(case, root, args, env):
    exclusion = outside_profile(case)
    if exclusion:
        return Result(case, "skipped", exclusion)
    if case.phase != "parse":
        if case.variant in {"module", "raw-module"}:
            return Result(case, "unsupported", "native module linking and Test262 host")
        if case.phase is not None:
            return Result(case, "unsupported", f"native {case.phase} error type reporting")
        if case.async_test and case.variant != "raw":
            return Result(case, "unsupported", "Test262 async harness and job completion")
        if case.includes or case.variant != "raw":
            return Result(case, "unsupported", "Test262 realm and harness evaluation")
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
    in_profile = selected - totals["skipped"]
    return {
        "selected_variants": selected,
        "selected_files": len({result.case.path for result in results}),
        "counts": {status: totals[status] for status in COUNTS},
        "passed_parse_negatives": sum(
            result.status == "passed" and result.case.phase == "parse" for result in results
        ),
        "executed_binaries": sum(result.executed for result in results),
        "passed_binaries": sum(result.status == "passed" and result.executed for result in results),
        "core_selected_variants": core,
        "aot_profile_variants": in_profile,
        "core_pass_rate_percent": round(100 * totals["passed"] / core, 3) if core else None,
        "aot_pass_rate_percent": round(100 * totals["passed"] / in_profile, 3) if in_profile else None,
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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path, help=f"clean Test262 checkout at {REVISION}")
    parser.add_argument("--shipment", type=Path, default=Path("target/debug/shipment"))
    parser.add_argument("--match", action="append", default=[],
                        help="glob relative to Test262 test/, repeatable")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--build-timeout", type=float, default=120)
    parser.add_argument("--run-timeout", type=float, default=10)
    parser.add_argument("--json", type=Path, help="write the complete result, including each variant")
    parser.add_argument("--baseline", type=Path,
                        help="fail if any previously passing variant loses its pass")
    args = parser.parse_args()
    if min(args.jobs, args.build_timeout, args.run_timeout) <= 0:
        parser.error("jobs and timeouts must be positive")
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
    with ThreadPoolExecutor(max_workers=args.jobs) as workers:
        results = list(workers.map(lambda case: run_case(case, root, args, env), selected))

    summary = summarize(results)
    report = {"schema": 1, "test262_revision": REVISION, "selection": args.match,
              "execution_path": DIRECT, "summary": summary}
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
    return int(bool(summary["counts"]["infrastructure_error"] or summary["counts"]["timeout"]))


if __name__ == "__main__":
    raise SystemExit(main())
