#!/usr/bin/env python3
"""Compare typed and general native lowering under the same benchmark run."""

import argparse
import json
import os
from pathlib import Path
import platform
import statistics
import tempfile

from native_algorithms import (
    EXAMPLES, ROOT, brute_route, deploy, route_fixture, run, timed, validate,
)

MODES = {"typed": [], "general": ["--no-type-specialization"]}
NODE = ROOT / "benchmarks/reference.cjs"


def build(shipment, source, directory, name, *, check_tree=False):
    binaries = {}
    for mode, flags in MODES.items():
        executable = directory / f"{name}-{mode}"
        if check_tree:
            project = directory / f"{name}-{mode}-project"
            run([shipment, "emit-rust", *flags, source, "-o", project])
            dependencies = run(["cargo", "tree", "--locked", "--manifest-path", project / "Cargo.toml"])
            if "boa" in dependencies.lower():
                raise RuntimeError(f"{project}: unexpected Boa dependency")
        log, milliseconds = timed([shipment, "build", "--release", *flags, source, "-o", executable])
        if "direct Rust compilation" not in log:
            raise RuntimeError(f"{name}: expected direct compilation")
        binaries[mode] = [executable]
        if check_tree:
            print(f"| {name} | {mode} | {milliseconds:.2f} | {executable.stat().st_size} |")
    return binaries


def measure(commands, data, repetitions, algorithm_only=False):
    expected = run(commands["Node"], data=data).splitlines()[0]
    samples = {mode: [] for mode in commands}
    for _ in range(repetitions):
        for mode, command in commands.items():
            output, elapsed = timed(command, data=data)
            lines = output.splitlines()
            if lines[0] != expected:
                raise RuntimeError(f"{mode}: expected {expected}, received {lines[0]}")
            if algorithm_only:
                elapsed = float(lines[1])
            samples[mode].append(elapsed)
    medians = [statistics.median(samples[mode]) for mode in ("typed", "general", "Node")]
    return " | ".join(f"{median:.2f}" for median in medians), expected


def algorithm_harness(directory, size, weights):
    source = (EXAMPLES / "shortest-route.js").read_text()
    solver, _, tail = source.rpartition("console.log(shortestRoute(readText()));")
    if not solver or tail.strip():
        raise RuntimeError("cannot separate the Shortest Route solver from its CLI entry")
    distances = [
        [0 if i == j else weights[tuple(sorted((i, j)))] for j in range(size)]
        for i in range(size)
    ]
    harness = directory / f"search-{size}.js"
    harness.write_text(
        solver
        + f"const graph = {json.dumps(distances)};\n"
        + f"const cities = {json.dumps(list(range(size)))};\n"
        + "const begin = performance.now();\n"
        + "const answer = search(graph, cities, -1, cities.length, 0);\n"
        + "const elapsed = performance.now() - begin;\n"
        + "console.log(answer);\nconsole.log(elapsed);\n"
    )
    return harness


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shipment", type=Path, default=ROOT / "target/debug/shipment")
    parser.add_argument("--repetitions", type=int, default=5)
    parser.add_argument("--deployment", action="store_true")
    options = parser.parse_args()
    if options.repetitions < 1:
        parser.error("--repetitions must be positive")
    if run(["node", "--version"]) != "v24.21.0":
        parser.error("use Node.js 24.21.0 as the reference")
    shipment = options.shipment.resolve()
    os.environ.setdefault("CARGO_TARGET_DIR", str(shipment.parent.parent))

    print(f"{platform.platform()}; {run(['getconf', 'GNU_LIBC_VERSION'])}")
    print(next((line for line in Path("/proc/cpuinfo").read_text().splitlines()
                if line.startswith("model name")), ""))
    print(f"{run(['rustc', '--version'])}; {run(['cargo', '--version'])}; Node {run(['node', '--version'])}")
    print(f"Cargo --release. Median of {options.repetitions} runs per deterministic input.")
    print("| Program | Mode | Build ms | Bytes |")
    print("| --- | --- | ---: | ---: |")
    with tempfile.TemporaryDirectory(prefix="ferricjs-specialization-") as temporary:
        directory = Path(temporary)
        balloons = directory / "burst-balloons.js"
        balloons.write_text(
            (EXAMPLES / "burst-balloons.js").read_text()
            + "\n" + (EXAMPLES / "burst-balloons-cli.js").read_text()
        )
        paths = {"balloons": balloons, "route": EXAMPLES / "shortest-route.js"}
        executables = {
            name: build(shipment, source, directory, name, check_tree=True)
            for name, source in paths.items()
        }
        reference = {name: ["node", NODE, source] for name, source in paths.items()}
        for mode in MODES:
            native = {name: binaries[mode] for name, binaries in executables.items()}
            validate(native, reference)
            if options.deployment:
                deploy(native)
        print("\nCorrectness passed for both modes against Node and the brute-force oracles.")
        if options.deployment:
            print("Both modes ran without source or toolchains in the offline Ubuntu 24.04 container.")
        print("\n| Workload | n | Typed ms | General ms | Node ms | Result |")
        print("| --- | ---: | ---: | ---: | ---: | ---: |")
        for size in (32, 64, 96):
            data = " ".join(str((index * 17 + 3) % 11) for index in range(size))
            timings, result = measure({**executables["balloons"], "Node": reference["balloons"]}, data, options.repetitions)
            print(f"| Burst Balloons CLI | {size} | {timings} | {result} |")
        for size in (6, 8, 9):
            data, weights = route_fixture(size)
            timings, result = measure({**executables["route"], "Node": reference["route"]}, data, options.repetitions)
            if int(result) != brute_route(size, weights):
                raise RuntimeError("Shortest Route CLI disagrees with brute force")
            print(f"| Shortest Route CLI | {size} | {timings} | {result} |")
            harness = algorithm_harness(directory, size, weights)
            binaries = build(shipment, harness, directory, f"search-{size}")
            timings, result = measure({**binaries, "Node": ["node", NODE, harness]}, None, options.repetitions, algorithm_only=True)
            if int(result) != brute_route(size, weights):
                raise RuntimeError("Shortest Route algorithm benchmark disagrees with brute force")
            print(f"| Shortest Route search only | {size} | {timings} | {result} |")


if __name__ == "__main__":
    main()
