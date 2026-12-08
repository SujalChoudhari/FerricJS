#!/usr/bin/env python3
"""Build, validate, and time the native algorithm examples against Node."""
import argparse
import functools
import itertools
import os
from pathlib import Path
import platform
import random
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
EXAMPLES = ROOT / "examples" / "algorithms"


def run(command, *, data=None):
    result = subprocess.run(command, input=data, cwd=ROOT, capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(f"{command} exited {result.returncode}: {result.stderr or result.stdout}")
    return result.stdout.strip()


def timed(command, *, data=None):
    start = time.perf_counter()
    output = run(command, data=data)
    return output, (time.perf_counter() - start) * 1_000


def expect(command, data, expected):
    actual = run(command, data=data)
    if actual != str(expected):
        raise RuntimeError(f"{command}: expected {expected}, got {actual!r}")


@functools.cache
def brute_balloons(nums):
    if not nums:
        return 0
    return max(
        (nums[i - 1] if i else 1)
        * value
        * (nums[i + 1] if i + 1 < len(nums) else 1)
        + brute_balloons(nums[:i] + nums[i + 1 :])
        for i, value in enumerate(nums)
    )


def route_fixture(size):
    weights = {
        (start, stop): 1 + (start * 13 + stop * 7) % 53
        for start in range(size)
        for stop in range(start + 1, size)
    }
    text = "".join(f"C{a} to C{b} = {value}\n" for (a, b), value in weights.items())
    return text, weights


def brute_route(size, weights):
    return min(
        sum(weights[tuple(sorted((a, b)))] for a, b in zip(route, route[1:]))
        for route in itertools.permutations(range(size))
    )


def validate(native, reference):
    balloons = [(3, 1, 5, 8), (1, 5), (0,), (7,), (0, 1, 0)]
    rng = random.Random(19)
    balloons += [tuple(rng.randrange(5) for _ in range(n)) for n in range(2, 8)]
    for nums in balloons:
        text = " ".join(map(str, nums))
        expected = brute_balloons(nums)
        for command in (native["balloons"], reference["balloons"]):
            expect(command, text, expected)
    expect([*native["balloons"], EXAMPLES / "balloons.txt"], None, 167)
    expect([*native["route"], EXAMPLES / "routes.txt"], None, 605)
    for command in (native["route"], reference["route"]):
        expect(command, (EXAMPLES / "routes.txt").read_text(), 605)
        for size in range(2, 7):
            text, weights = route_fixture(size)
            expect(command, text, brute_route(size, weights))


def deploy(native):
    script = r"""
        test "$(uname -m)" = x86_64
        ldd --version | grep -q '2.39'
        for tool in node cargo rustc; do
            if command -v "$tool"; then exit 1; fi
        done
        test "$(printf '3 1 5 8\n' | /balloons)" = 167
        test "$(printf 'London to Dublin = 464\nLondon to Belfast = 518\nDublin to Belfast = 141\n' | /route)" = 605
    """
    container = run(["docker", "create", "--network", "none", "ubuntu:24.04", "sh", "-eu", "-c", script])
    try:
        for name, command in native.items():
            run(["docker", "cp", command[0], f"{container}:/{name}"])
        run(["docker", "start", "--attach", container])
        assert run(["docker", "inspect", "-f", "{{.State.ExitCode}}", container]) == "0"
    finally:
        run(["docker", "rm", "-f", container])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--shipment", type=Path, default=ROOT / "target/debug/shipment")
    parser.add_argument("--repetitions", type=int, default=5)
    parser.add_argument("--verify-only", action="store_true")
    parser.add_argument("--no-type-specialization", action="store_true")
    parser.add_argument("--deployment", action="store_true")
    options = parser.parse_args()
    if options.repetitions < 1:
        parser.error("--repetitions must be positive")
    shipment = options.shipment.resolve()
    os.environ.setdefault("CARGO_TARGET_DIR", str(shipment.parent.parent))
    if run(["node", "--version"]) != "v24.21.0":
        parser.error("the reference commands require Node.js v24.21.0")
    inference_options = ["--no-type-specialization"] if options.no_type_specialization else []
    with tempfile.TemporaryDirectory(prefix="ferricjs-bench-") as temporary:
        directory = Path(temporary)
        merged = directory / "burst-balloons.js"
        merged.write_text((EXAMPLES / merged.name).read_text() + "\n" + (EXAMPLES / "burst-balloons-cli.js").read_text())
        sources = {"balloons": merged, "route": EXAMPLES / "shortest-route.js"}
        native = {}
        reference = {}
        builds = {}
        for name, source in sources.items():
            executable = directory / name
            project = directory / f"{name}-rust"
            run([shipment, "emit-rust", *inference_options, source, "-o", project])
            tree = run(["cargo", "tree", "--locked", "--manifest-path", project / "Cargo.toml"])
            if "boa" in tree.lower():
                raise RuntimeError(f"{name}: the emitted project depends on Boa")
            log, duration = timed([shipment, "build", "--release", *inference_options, source, "-o", executable])
            if "direct Rust compilation" not in log:
                raise RuntimeError(f"{name}: the compiler selected the wrong execution path")
            builds[name] = duration
            native[name] = [executable]
            reference[name] = ["node", ROOT / "benchmarks/reference.cjs", source]
        validate(native, reference)
        print("Both native programs matched Node and the brute-force oracles.")
        if options.deployment:
            deploy(native)
            print("Both native programs passed the clean Ubuntu 24.04 deployment check.")
        if options.verify_only:
            return

        cpu = next(
            (line.split(":", 1)[1].strip() for line in Path("/proc/cpuinfo").read_text().splitlines()
             if line.startswith("model name")),
            platform.processor(),
        )
        print(f"OS: {run(['uname', '-srmo'])}; CPU: {cpu}; libc: {run(['getconf', 'GNU_LIBC_VERSION'])}")
        print(f"Toolchains: {run(['rustc', '--version'])}; {run(['cargo', '--version'])}; Node {run(['node', '--version'])}")
        mode = "disabled" if options.no_type_specialization else "enabled"
        print(f"Build profile: Cargo --release. Type specialization: {mode}. Build time includes shipment and Cargo with the current cache.")
        for name, duration in builds.items():
            print(f"Build {name}: {duration:.2f} ms")
        print(f"Median of {options.repetitions} executions, including startup, stdin parsing, and output.")
        print("| workload | n | native ms | Node ms | result |")
        print("| --- | ---: | ---: | ---: | ---: |")
        workloads = {
            "balloons": [(n, " ".join(str((i * 17 + 3) % 11) for i in range(n))) for n in (32, 64, 96)],
            "route": [(n, route_fixture(n)[0]) for n in (6, 8, 9)],
        }
        for name, cases in workloads.items():
            for size, text in cases:
                expected = run(reference[name], data=text)
                native_times = []
                node_times = []
                for _ in range(options.repetitions):
                    for command, samples in ((native[name], native_times), (reference[name], node_times)):
                        result, duration = timed(command, data=text)
                        if result != expected:
                            raise RuntimeError(f"{name} n={size}: {result!r} != {expected!r}")
                        samples.append(duration)
                print(f"| {name} | {size} | {statistics.median(native_times):.2f} | {statistics.median(node_times):.2f} | {expected} |")


if __name__ == "__main__":
    main()
