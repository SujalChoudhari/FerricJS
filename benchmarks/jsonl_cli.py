#!/usr/bin/env python3
"""Measure the same JSON Lines command across script and standalone builds."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
EXAMPLE = ROOT / "examples/cli/jsonl"


def invoke(command, *, cwd=ROOT):
    started = time.perf_counter()
    result = subprocess.run(command, cwd=cwd, capture_output=True, check=True, timeout=600)
    return result, (time.perf_counter() - started) * 1000


def version(command):
    return invoke([command, "--version"])[0].stdout.decode().splitlines()[0]


def benchmark(args, directory):
    os.environ.setdefault("CARGO_TARGET_DIR", str(args.shipment.parent.parent))
    commands = {"node": ["node", EXAMPLE / "reference.mjs"]}
    metadata = {"node": {"version": version("node")}}
    ferric = directory / "ferric"
    targets = {"ferricjs": (args.shipment, ferric, [
        args.shipment, "build", "--release", "--aot-only", EXAMPLE / "main.mjs", "-o", ferric,
    ])}
    if args.bun:
        binary = directory / "bun-bin"
        targets["bun"] = (args.bun, binary, [
            args.bun, "build", EXAMPLE / "reference.mjs", "--compile", "--outfile", binary,
        ])
    if args.deno:
        binary = directory / "deno-bin"
        targets["deno"] = (args.deno, binary, [
            args.deno, "compile", f"--allow-read={directory}", "-o", binary, EXAMPLE / "reference.mjs",
        ])
    for runtime, (compiler, binary, command) in targets.items():
        metadata[runtime] = {"version": version(compiler)}
        try:
            _, build_ms = invoke(command)
        except subprocess.CalledProcessError as error:
            if runtime == "ferricjs":
                raise RuntimeError(error.stderr.decode(errors="replace")) from error
            metadata[runtime]["build_error"] = error.stderr.decode(errors="replace").strip()
            continue
        commands[runtime] = [binary]
        metadata[runtime].update(build_ms=build_ms, executable_bytes=binary.stat().st_size)

    rows = {}
    inputs = {}
    for name, count in [("tiny", 3), ("large", args.records)]:
        data = directory / (name + ".jsonl")
        data.write_text("".join(
            json.dumps({"id": i, "city": "Northgate"} if i % 3 == 0 else {"id": i}) + "\n"
            for i in range(count)
        ), encoding="utf-8")
        expected = {"records": count, "matched": (count + 2) // 3}
        inputs[name] = {"records": count, "bytes": data.stat().st_size}
        samples = {runtime: [] for runtime in commands}
        for _ in range(args.repetitions):
            for runtime, command in commands.items():
                result, elapsed = invoke([*command, "--field", "city", data])
                if result.stderr or json.loads(result.stdout) != expected:
                    raise RuntimeError(f"{runtime} disagreed with the expected {name} result")
                samples[runtime].append(elapsed)
        rows[name] = {}
        for runtime, command in commands.items():
            rss_file = directory / "rss.txt"
            result, _ = invoke([
                "/usr/bin/time", "-f", "%M", "-o", rss_file,
                *command, "--field", "city", data,
            ])
            if result.stderr or json.loads(result.stdout) != expected:
                raise RuntimeError(f"{runtime} disagreed during the {name} RSS measurement")
            median = statistics.median(samples[runtime])
            rows[name][runtime] = {
                "median_ms": median, "min_ms": min(samples[runtime]), "max_ms": max(samples[runtime]),
                "peak_rss_kib": int(rss_file.read_text()),
                "mib_per_second": data.stat().st_size * 1000 / (median * 1024**2),
                "samples_ms": samples[runtime],
            }
    with args.shipment.open("rb") as executable:
        compiler_hash = hashlib.file_digest(executable, "sha256").hexdigest()
    return {
        "platform": platform.platform(), "shipment_sha256": compiler_hash,
        "repetitions": args.repetitions, "inputs": inputs, "runtimes": metadata, "workloads": rows,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shipment", type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--bun", help="Bun binary for the optional standalone comparison")
    parser.add_argument("--deno", help="Deno binary for the optional standalone comparison")
    parser.add_argument("--repetitions", type=int, default=7)
    parser.add_argument("--records", type=int, default=50_000)
    parser.add_argument("--json-out", type=Path)
    args = parser.parse_args()
    if min(args.repetitions, args.records) < 1:
        parser.error("repetitions and records must be positive")
    with tempfile.TemporaryDirectory(prefix="ferricjs-jsonl-") as temp:
        report = benchmark(args, Path(temp))
    result = json.dumps(report, indent=2) + "\n"
    if args.json_out:
        args.json_out.write_text(result, encoding="utf-8")
    print(result, end="")


if __name__ == "__main__":
    main()
