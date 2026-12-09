#!/usr/bin/env python3
"""Shared correctness and benchmark runner for FerricJS native workloads."""

import argparse
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import sys
import tempfile
import time

AOC_DIR = Path(__file__).resolve().parent
ROOT = AOC_DIR.parent.parent
NODE_REF = ROOT / "benchmarks/reference.cjs"


def run_cmd(cmd, cwd=ROOT, timeout=60):
    t0 = time.perf_counter()
    proc = subprocess.run(
        [str(c) for c in cmd],
        cwd=cwd,
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    dt = (time.perf_counter() - t0) * 1000.0
    if proc.returncode != 0:
        raise RuntimeError(
            f"Command failed ({proc.returncode}): {' '.join(str(c) for c in cmd)}\n{proc.stderr}"
        )
    return proc.stdout, proc.stderr, dt


def build_workload(shipment, solver_path, out_dir, slug, flags, check_tree=False):
    exe = out_dir / f"{slug}-bin"
    if check_tree:
        proj = out_dir / f"{slug}-proj"
        run_cmd([shipment, "emit-rust", *flags, solver_path, "-o", proj])
        tree_out, _, _ = run_cmd(
            ["cargo", "tree", "--locked", "--manifest-path", proj / "Cargo.toml"]
        )
        if "boa" in tree_out.lower():
            raise RuntimeError(f"{slug}: unexpected Boa dependency in emitted Rust")
    out, err, build_ms = run_cmd(
        [shipment, "build", "--release", *flags, solver_path, "-o", exe],
        timeout=120,
    )
    combined = out + err
    if "direct Rust compilation" not in combined:
        raise RuntimeError(f"{slug}: expected direct Rust compilation, got:\n{combined}")
    return exe, build_ms, exe.stat().st_size


def measure_cmd(cmd, expected, repetitions, warmup=1):
    for _ in range(warmup):
        out, _, _ = run_cmd(cmd, timeout=60)
        lines = out.strip().splitlines()
        if not lines or lines[0] != expected:
            raise RuntimeError(f"Mismatch: expected {expected!r}, got {lines!r}")

    solver_samples = []
    cli_samples = []
    for _ in range(repetitions):
        out, _, cli_ms = run_cmd(cmd, timeout=60)
        lines = out.strip().splitlines()
        if not lines or lines[0] != expected:
            raise RuntimeError(f"Mismatch: expected {expected!r}, got {lines!r}")
        solver_ms = float(lines[1]) if len(lines) > 1 else cli_ms
        solver_samples.append(solver_ms)
        cli_samples.append(cli_ms)

    return {
        "solver_median": statistics.median(solver_samples),
        "solver_stdev": statistics.stdev(solver_samples) if len(solver_samples) > 1 else 0.0,
        "cli_median": statistics.median(cli_samples),
        "samples": solver_samples,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shipment", type=Path, default=ROOT / "target/debug/shipment")
    parser.add_argument("--manifest", type=Path, default=AOC_DIR / "manifest.json")
    parser.add_argument("--solvers-dir", type=Path, default=AOC_DIR / "solvers")
    parser.add_argument("--repetitions", type=int, default=3)
    parser.add_argument("--only", type=str, default="")
    parser.add_argument("--skip-general", action="store_true")
    parser.add_argument("--json-out", type=Path, default=None)
    args = parser.parse_args()

    shipment = args.shipment.resolve()
    os.environ.setdefault("CARGO_TARGET_DIR", str(shipment.parent.parent))

    manifest = json.loads(args.manifest.read_text())
    oracle_answers = {}
    if args.manifest.resolve() == AOC_DIR / "manifest.json":
        oracle_answers = json.loads((AOC_DIR / "answers.json").read_text())
    slugs = sorted(manifest.keys())
    if args.only:
        wanted = set(args.only.split(","))
        slugs = [s for s in slugs if s in wanted]

    node_ver = run_cmd(["node", "--version"])[0].strip()
    rustc_ver = run_cmd(["rustc", "--version"])[0].strip()
    print(f"Platform: {platform.platform()}")
    print(f"Toolchain: {rustc_ver}; Node {node_ver}")
    print(f"Repetitions: {args.repetitions} (+1 warmup)\n")

    results = []
    with tempfile.TemporaryDirectory(prefix="ferricjs-bench-") as tmp:
        tmp_dir = Path(tmp)
        for slug in slugs:
            solver = args.solvers_dir / f"{slug}.js"
            small_fix = args.manifest.parent / manifest[slug]["small"]
            stress_fix = args.manifest.parent / manifest[slug]["stress"]

            typed_exe, build_ms, size_bytes = build_workload(
                shipment, solver, tmp_dir, f"{slug}-typed", [], check_tree=True
            )

            # 1. Correctness check on small & stress against Node
            for kind, fix in (("small", small_fix), ("stress", stress_fix)):
                node_out, _, _ = run_cmd(["node", NODE_REF, solver, fix], timeout=60)
                reference = node_out.strip().splitlines()[0]
                expected = oracle_answers.get(slug, {}).get(kind, reference)
                if reference != expected:
                    raise RuntimeError(
                        f"{slug} ({kind}): Node returned {reference!r}, oracle expected {expected!r}"
                    )
                nat_out, _, _ = run_cmd([typed_exe, fix], timeout=60)
                actual = nat_out.strip().splitlines()[0]
                if actual != expected:
                    raise RuntimeError(
                        f"{slug} ({kind}): expected {expected!r}, got {actual!r}"
                    )

            # 2. Measure stress workload
            node_out, _, _ = run_cmd(["node", NODE_REF, solver, stress_fix], timeout=60)
            expected = node_out.strip().splitlines()[0]

            typed_stats = measure_cmd([typed_exe, stress_fix], expected, args.repetitions)
            node_stats = measure_cmd(
                ["node", NODE_REF, solver, stress_fix], expected, args.repetitions
            )

            general_stats = None
            general_error = None
            if not args.skip_general:
                try:
                    gen_exe, _, _ = build_workload(
                        shipment,
                        solver,
                        tmp_dir,
                        f"{slug}-gen",
                        ["--no-type-specialization"],
                    )
                    general_stats = measure_cmd([gen_exe, stress_fix], expected, args.repetitions)
                except (RuntimeError, subprocess.TimeoutExpired) as error:
                    general_error = str(error)

            row = {
                "slug": slug,
                "answer": expected,
                "build_ms": build_ms,
                "bytes": size_bytes,
                "typed_solver_ms": typed_stats["solver_median"],
                "typed_cli_ms": typed_stats["cli_median"],
                "node_solver_ms": node_stats["solver_median"],
                "node_cli_ms": node_stats["cli_median"],
                "general_solver_ms": general_stats["solver_median"] if general_stats else None,
                "general_cli_ms": general_stats["cli_median"] if general_stats else None,
                "general_error": general_error,
                "solver_samples_ms": {
                    "typed": typed_stats["samples"],
                    "node": node_stats["samples"],
                    "general": general_stats["samples"] if general_stats else [],
                },
            }
            results.append(row)
            ratio = row["node_solver_ms"] / max(row["typed_solver_ms"], 1e-6)
            gen_str = f"{row['general_solver_ms']:.2f}" if row["general_solver_ms"] is not None else "-"
            print(
                f"{slug:10s} | typed={row['typed_solver_ms']:8.2f} ms | gen={gen_str:>8s} ms | "
                f"node={row['node_solver_ms']:8.2f} ms | speedup={ratio:5.2f}x | cli={row['typed_cli_ms']:6.2f} vs {row['node_cli_ms']:6.2f}"
            )
            sys.stdout.flush()

    if args.json_out:
        args.json_out.write_text(json.dumps(results, indent=2) + "\n")

    faster_solver = sum(1 for r in results if r["typed_solver_ms"] < r["node_solver_ms"])
    faster_cli = sum(1 for r in results if r["typed_cli_ms"] < r["node_cli_ms"])
    print(f"\nSummary: {faster_solver}/{len(results)} faster than Node (solver-only), "
          f"{faster_cli}/{len(results)} faster than Node (CLI).")


if __name__ == "__main__":
    main()
