#!/usr/bin/env python3
"""Compare the native and JavaScript executions of the repository's two workload suites."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile

from run_suite import ROOT, build_workload, run_cmd


def output(command):
    stdout, stderr, elapsed = run_cmd(command, timeout=120)
    lines = stdout.strip().splitlines()
    if len(lines) != 2 or stderr:
        raise RuntimeError(f"expected answer and solver time, got {stdout!r}, stderr {stderr!r}")
    solver_ms = float(lines[1])
    return lines[0], solver_ms, elapsed


def compare(manifest, commands, repetitions):
    answers = {}
    errors = {}
    timed = {}
    for kind, fixture in manifest.items():
        answers[kind] = {}
        for engine, command in commands.items():
            try:
                answers[kind][engine], _, _ = output([*command, fixture])
            except (RuntimeError, subprocess.TimeoutExpired, ValueError) as error:
                errors[f"{kind}:{engine}"] = str(error)
    for engine, command in commands.items():
        if "stress" not in answers or engine not in answers["stress"]:
            continue
        try:
            solver, cli = [], []
            for _ in range(repetitions):
                answer, elapsed_solver, elapsed_cli = output([*command, manifest["stress"]])
                if answer != answers["stress"].get("node"):
                    raise RuntimeError(f"answer {answer!r} differs from Node {answers['stress'].get('node')!r}")
                solver.append(elapsed_solver)
                cli.append(elapsed_cli)
            timed[engine] = {
                "solver_ms_median": statistics.median(solver),
                "cli_ms_median": statistics.median(cli),
                "solver_samples_ms": solver,
                "cli_samples_ms": cli,
            }
        except (RuntimeError, subprocess.TimeoutExpired, ValueError) as error:
            errors[f"timing:{engine}"] = str(error)
    return answers, timed, errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shipment", type=Path, default=ROOT / "target/debug/shipment")
    parser.add_argument("--bun", default="bun")
    parser.add_argument("--deno", default="deno")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--only", action="append", help="run the named workload; repeat for more")
    parser.add_argument("--json-out", required=True, type=Path)
    args = parser.parse_args()
    if args.repetitions < 1:
        parser.error("--repetitions must be positive")

    reference = ROOT / "benchmarks/reference.cjs"
    engines = {
        "node": ["node"],
        "bun": [args.bun],
        "deno": [args.deno],
    }
    versions = {key: run_cmd([*command, "--version"])[0].splitlines()[0]
                for key, command in engines.items()}
    engines["deno"] += ["run", f"--allow-read={ROOT}"]
    if versions["node"] != "v24.21.0":
        parser.error(f"expected Node v24.21.0, got {versions['node']}")
    shipment = args.shipment.resolve()

    rows = []
    oracle_answers = json.loads((ROOT / "benchmarks/aoc/answers.json").read_text())
    with tempfile.TemporaryDirectory(prefix="ferricjs-cross-runtime-") as tmp:
        output_dir = Path(tmp)
        os.environ.setdefault("CARGO_TARGET_DIR", str(output_dir / "target"))
        for suite in ("aoc", "suite30"):
            directory = ROOT / "benchmarks" / suite
            for slug, files in sorted(json.loads((directory / "manifest.json").read_text()).items()):
                if args.only and slug not in args.only:
                    continue
                solver = directory / "solvers" / f"{slug}.js"
                fixtures = {kind: directory / file for kind, file in files.items()}
                commands = {key: [*command, reference, solver] for key, command in engines.items()}
                native_error = None
                try:
                    exe, build_ms, size = build_workload(
                        shipment, solver, output_dir, slug, [], check_tree=True
                    )
                    commands["ferricjs"] = [exe]
                except (RuntimeError, subprocess.TimeoutExpired) as error:
                    native_error = str(error)
                    build_ms, size = None, None
                answers, timings, errors = compare(fixtures, commands, args.repetitions)
                if native_error:
                    errors["build:ferricjs"] = native_error
                if suite == "aoc":
                    for kind, expected in oracle_answers[slug].items():
                        for engine, actual in answers[kind].items():
                            if actual != expected:
                                errors[f"oracle:{kind}:{engine}"] = f"{actual!r} != {expected!r}"
                matched = all(len(values) == 4 and len(set(values.values())) == 1
                              for values in answers.values())
                matched = matched and not any(key.startswith("oracle:") for key in errors)
                rows.append({
                    "suite": suite, "slug": slug, "answers": answers, "matches": matched,
                    "timings": timings, "errors": errors, "native_build_ms": build_ms,
                    "native_bytes": size,
                    "fixtures_sha256": {
                        kind: hashlib.sha256(fixture.read_bytes()).hexdigest()
                        for kind, fixture in fixtures.items()
                    },
                })
                print(f"{suite}/{slug}: {'matched' if matched else 'mismatch'}", flush=True)
    if args.only and set(args.only) != {row["slug"] for row in rows}:
        parser.error("--only contains an unknown workload")
    report = {
        "platform": platform.platform(), "versions": versions, "samples": args.repetitions,
        "rustc": run_cmd(["rustc", "--version"])[0].strip(), "rows": rows,
        "shipment_version": run_cmd([shipment, "--version"])[0].strip(),
        "shipment_sha256": hashlib.sha256(shipment.read_bytes()).hexdigest(),
    }
    args.json_out.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return int(any(not row["matches"] or row["errors"] for row in rows))


if __name__ == "__main__":
    raise SystemExit(main())
