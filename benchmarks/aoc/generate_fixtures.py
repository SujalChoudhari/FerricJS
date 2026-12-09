#!/usr/bin/env python3
"""Generate deterministic small and stress fixtures for the 15 AoC workloads."""

import json
from pathlib import Path
from random import Random

ROOT = Path(__file__).resolve().parent
FIXTURES = ROOT / "fixtures"


def write_fixture(slug: str, kind: str, content: str):
    d = FIXTURES / slug
    d.mkdir(parents=True, exist_ok=True)
    p = d / f"{kind}.txt"
    p.write_text(content.rstrip("\n") + "\n")
    return str(p.relative_to(ROOT))


def gen_2015_22():
    # Boss HP & Damage (Part 2 Hard Mode)
    small = "Hit Points: 14\nDamage: 8\n"
    stress = "Hit Points: 58\nDamage: 9\n"
    return small, stress


def gen_2016_11():
    # Part 2 adds 2 extra pairs on floor 0.
    # Small: 1 valid pair on floor 1 -> 3 pairs total
    small = (
        "The first floor contains nothing relevant.\n"
        "The second floor contains a hydrogen generator and a hydrogen-compatible microchip.\n"
        "The third floor contains nothing relevant.\n"
        "The fourth floor contains nothing relevant.\n"
    )
    # Stress: 3 pairs + 2 Part-2 pairs = 5 pairs total
    stress = (
        "The first floor contains a polonium generator, a thulium generator, a thulium-compatible microchip, a promethium generator, a ruthenium generator, a ruthenium-compatible microchip, a cobalt generator, and a cobalt-compatible microchip.\n"
        "The second floor contains a polonium-compatible microchip and a promethium-compatible microchip.\n"
        "The third floor contains nothing relevant.\n"
        "The fourth floor contains nothing relevant.\n"
    )
    # Wait: 5+2=7 pairs in BFS without pruning can take huge memory; let's use 3 pairs + 2 = 5 pairs for stress:
    stress = (
        "The first floor contains a strontium generator, a strontium-compatible microchip, a plutonium generator, and a plutonium-compatible microchip.\n"
        "The second floor contains a thulium generator.\n"
        "The third floor contains a thulium-compatible microchip.\n"
        "The fourth floor contains nothing relevant.\n"
    )
    return small, stress


def gen_2017_18():
    # Duet Part 2: two programs exchanging values and sorting/counting
    small = "\n".join([
        "snd 1",
        "snd 2",
        "snd p",
        "rcv a",
        "rcv b",
        "rcv c",
        "rcv d",
    ])
    # Stress: generate 1500 pseudorandom values via LCG and bubble/exchange-sort them between p0 and p1
    stress = "\n".join([
        "set i 31",
        "set a 1",
        "mul p 17",
        "jgz p p",
        "mul a 2",
        "add i -1",
        "jgz i -2",
        "add a -1",
        "set i 400",
        "set p 918",
        "mul p 8505",
        "mod p a",
        "mul p 129749",
        "add p 12345",
        "mod p a",
        "set b p",
        "mod b 10000",
        "snd b",
        "add i -1",
        "jgz i -9",
        "jgz a 3",
        "rcv b",
        "jgz b -1",
        "set f 0",
        "set i 399",
        "rcv a",
        "rcv b",
        "set p a",
        "mul p -1",
        "add p b",
        "jgz p 4",
        "snd a",
        "set a b",
        "jgz 1 3",
        "snd b",
        "set f 1",
        "add i -1",
        "jgz i -11",
        "snd a",
        "jgz f -16",
        "jgz a -19",
    ])
    return small, stress


def gen_2018_23():
    small = "\n".join([
        "pos=<10,12,12>, r=2",
        "pos=<12,14,12>, r=2",
        "pos=<16,12,12>, r=4",
        "pos=<14,14,14>, r=6",
        "pos=<50,50,50>, r=200",
        "pos=<10,10,10>, r=5",
    ])
    # Stress: 150 nanobots clustered tightly around a target point + outliers
    lines = []
    tx, ty, tz = 123456, -234567, 345678
    for i in range(150):
        h = (i * 1103515245 + 12345) & 0x7FFFFFFF
        dx = ((h % 20001) - 10000)
        dy = (((h >> 5) % 20001) - 10000)
        dz = (((h >> 10) % 20001) - 10000)
        if i < 120:
            r = abs(dx) + abs(dy) + abs(dz) + (i % 3)
            lines.append(f"pos=<{tx + dx},{ty + dy},{tz + dz}>, r={r}")
        else:
            lines.append(f"pos=<{dx * 30},{dy * 30},{dz * 30}>, r=1000")
    return small, "\n".join(lines)


def gen_2019_18():
    small = "\n".join([
        "#######",
        "#a.#Cd#",
        "##...##",
        "##.@.##",
        "##...##",
        "#cB#Ab#",
        "#######",
    ])
    # Stress: 15x15 grid with center '@' at (7,7) and 12 keys (a..l) across 4 quadrants
    stress = "\n".join([
        "###############",
        "#d.C..#.#..e.a#",
        "#.###.#.#.###.#",
        "#c..A.#.#.b.B.#",
        "#.....#.#.....#",
        "###.###.###.###",
        "#......#......#",
        "#......@......#",
        "#......#......#",
        "###.###.###.###",
        "#g.H..#.#..i.f#",
        "#.###.#.#.###.#",
        "#k..L.#.#.j.J.#",
        "#l..E.....D.h.#",
        "###############",
    ])
    return small, stress


def gen_2020_20():
    # Generate a 3x3 (small) and 5x5 (stress) jigsaw with sea monsters embedded.
    def make_jigsaw(side, tile_n, seed):
        inner = tile_n - 2
        img_n = side * inner
        # Build base image
        img = [[((r * 7 + c * 13 + seed) % 5 == 0) for c in range(img_n)] for r in range(img_n)]
        monster = [
            "                  # ",
            "#    ##    ##    ###",
            " #  #  #  #  #  #   ",
        ]
        # Stamp 2 sea monsters
        for mr0, mc0 in [(1, 1), (max(1, img_n - 5), max(1, img_n - 22))]:
            if mr0 + 2 < img_n and mc0 + 19 < img_n:
                for dr, row in enumerate(monster):
                    for dc, ch in enumerate(row):
                        if ch == "#":
                            img[mr0 + dr][mc0 + dc] = True
        # Adjacent borders share corner pixels. Distinct edges (including
        # reversals) keep the tiles from being assembled into unrelated images.
        rng = Random(seed)
        corners = [[bool(rng.randrange(2)) for _ in range(side + 1)] for _ in range(side + 1)]
        used_edges = set()

        def edge(start, stop):
            while True:
                bits = (start, *(bool(rng.randrange(2)) for _ in range(tile_n - 2)), stop)
                canonical = min(bits, bits[::-1])
                if canonical not in used_edges:
                    used_edges.add(canonical)
                    return bits

        h_borders = [[edge(corners[r][c], corners[r][c + 1]) for c in range(side)]
                     for r in range(side + 1)]
        v_borders = [[edge(corners[r][c], corners[r + 1][c]) for c in range(side + 1)]
                     for r in range(side)]

        tiles = []
        tid = 1001
        for br in range(side):
            for bc in range(side):
                g = [[False] * tile_n for _ in range(tile_n)]
                for i in range(tile_n):
                    g[0][i] = h_borders[br][bc][i]
                    g[tile_n - 1][i] = h_borders[br + 1][bc][i]
                    g[i][0] = v_borders[br][bc][i]
                    g[i][tile_n - 1] = v_borders[br][bc + 1][i]
                for r in range(inner):
                    for c in range(inner):
                        g[r + 1][c + 1] = img[br * inner + r][bc * inner + c]
                # Rotate/flip deterministically
                ori = (br * 3 + bc * 5 + seed) % 8
                if ori & 4:
                    g = [list(reversed(row)) for row in g]
                for _ in range(ori & 3):
                    g = [[g[tile_n - 1 - c][r] for c in range(tile_n)] for r in range(tile_n)]
                tiles.append((tid, g))
                tid += 13
        # Deterministic shuffle
        tiles.sort(key=lambda x: ((x[0] * 2654435761) & 0xFFFFFFFF))
        blocks = []
        for tid, g in tiles:
            rows_str = [f"Tile {tid}:"] + ["".join("#" if cell else "." for cell in row) for row in g]
            blocks.append("\n".join(rows_str))
        return "\n\n".join(blocks)

    return make_jigsaw(3, 10, 1), make_jigsaw(5, 10, 7)


def gen_2021_19():
    def make_scanners(num_scanners, num_beacons, seed):
        # Generate random beacons in 3D space and overlapping scanner views
        pts = []
        x = seed
        for i in range(num_beacons):
            x = (x * 1664525 + 1013904223) & 0xFFFFFFFF
            px = (x % 3000) - 1500
            x = (x * 1664525 + 1013904223) & 0xFFFFFFFF
            py = (x % 3000) - 1500
            x = (x * 1664525 + 1013904223) & 0xFFFFFFFF
            pz = (x % 3000) - 1500
            pts.append((px, py, pz))

        def rot(p, ori):
            rx, ry, rz = p
            facing = ori >> 2
            roll = ori & 3
            if facing == 1: rx, ry, rz = -rx, -ry, rz
            elif facing == 2: rx, ry, rz = ry, -rx, rz
            elif facing == 3: rx, ry, rz = -ry, rx, rz
            elif facing == 4: rx, ry, rz = rz, ry, -rx
            elif facing == 5: rx, ry, rz = -rz, ry, rx
            for _ in range(roll):
                ry, rz = -rz, ry
            return (rx, ry, rz)

        blocks = []
        for s in range(num_scanners):
            if s == 0:
                sx, sy, sz, ori = 0, 0, 0, 0
                subset = pts[:min(25, len(pts))]
            else:
                sx = (s * 1100) % 2400 - 1200
                sy = (s * 700) % 2400 - 1200
                sz = (s * 900) % 2400 - 1200
                ori = (s * 7 + seed) % 24
                # Ensure >= 14 points overlap with scanner 0/previous
                start = (s - 1) * 3 % max(1, len(pts) - 20)
                subset = pts[:16] + pts[start:start + 8]
            lines = [f"--- scanner {s} ---"]
            for p in subset:
                # inverse shift + inverse rot? Actually just forward: world = rot(local) + pos
                # So local = inv_rot(world - pos). Easier: find ori's inverse by trying all 24
                dp = (p[0] - sx, p[1] - sy, p[2] - sz)
                for o2 in range(24):
                    if rot(dp, o2) == dp and o2 == 0:
                        pass
                # Brute-force inverse rotation
                inv_p = None
                for cand in range(24):
                    pass
                # Actually just pick local = rot(dp, ori)
                lp = rot(dp, ori)
                lines.append(f"{lp[0]},{lp[1]},{lp[2]}")
            blocks.append("\n".join(lines))
        return "\n\n".join(blocks)

    return make_scanners(3, 25, 42), make_scanners(12, 60, 99)


def gen_2021_23():
    small = "\n".join([
        "#############",
        "#...........#",
        "###B#A#C#D###",
        "  #A#B#C#D#",
        "  #########",
    ])
    stress = "\n".join([
        "#############",
        "#...........#",
        "###B#C#B#D###",
        "  #A#D#C#A#",
        "  #########",
    ])
    return small, stress


def gen_2022_16():
    small = "\n".join([
        "Valve AA has flow rate=0; tunnels lead to valves DD, II, BB",
        "Valve BB has flow rate=13; tunnels lead to valves CC, AA",
        "Valve CC has flow rate=2; tunnels lead to valves DD, BB",
        "Valve DD has flow rate=20; tunnels lead to valves CC, AA, EE",
        "Valve EE has flow rate=3; tunnels lead to valves FF, DD",
        "Valve FF has flow rate=0; tunnels lead to valves EE, GG",
        "Valve GG has flow rate=0; tunnels lead to valves FF, HH",
        "Valve HH has flow rate=22; tunnel leads to valve GG",
        "Valve II has flow rate=0; tunnels lead to valves AA, JJ",
        "Valve JJ has flow rate=21; tunnel leads to valve II",
    ])
    # Stress: 20 valves with 14 non-zero flow rates
    lines = [
        "Valve AA has flow rate=0; tunnels lead to valves BB, CC, DD",
        "Valve BB has flow rate=14; tunnels lead to valves AA, EE, FF",
        "Valve CC has flow rate=0; tunnels lead to valves AA, GG, HH",
        "Valve DD has flow rate=19; tunnels lead to valves AA, II, JJ",
        "Valve EE has flow rate=7; tunnels lead to valves BB, KK",
        "Valve FF has flow rate=0; tunnels lead to valves BB, LL",
        "Valve GG has flow rate=23; tunnels lead to valves CC, MM",
        "Valve HH has flow rate=11; tunnels lead to valves CC, NN",
        "Valve II has flow rate=0; tunnels lead to valves DD, OO",
        "Valve JJ has flow rate=16; tunnels lead to valves DD, PP",
        "Valve KK has flow rate=5; tunnels lead to valves EE, QQ",
        "Valve LL has flow rate=21; tunnels lead to valves FF, RR",
        "Valve MM has flow rate=9; tunnels lead to valves GG, SS",
        "Valve NN has flow rate=0; tunnels lead to valves HH, TT",
        "Valve OO has flow rate=18; tunnels lead to valves II, AA",
        "Valve PP has flow rate=12; tunnels lead to valves JJ, BB",
        "Valve QQ has flow rate=25; tunnels lead to valves KK, CC",
        "Valve RR has flow rate=8; tunnels lead to valves LL, DD",
        "Valve SS has flow rate=15; tunnels lead to valves MM, EE",
        "Valve TT has flow rate=17; tunnels lead to valves NN, FF",
    ]
    return small, "\n".join(lines)


def gen_2022_17():
    small = ">>><<><>><<<>><>>><<<>>><<<><<<>><>><<>>\n"
    # Stress: 10091-char deterministic jet pattern (standard AoC input length)
    s = []
    x = 1234567
    for _ in range(10091):
        x = (x * 1103515245 + 12345) & 0x7FFFFFFF
        s.append(">" if (x >> 16) & 1 else "<")
    return small, "".join(s) + "\n"


def gen_2022_24():
    small = "\n".join([
        "#.######",
        "#>>.<^<#",
        "#.<..<<#",
        "#>v.><>#",
        "#<^v^^>#",
        "######.#",
    ])
    # Stress: 22x82 blizzard grid
    rows, cols = 22, 82
    grid = [["#" for _ in range(cols)] for _ in range(rows)]
    grid[0][1] = "."
    grid[rows - 1][cols - 2] = "."
    chars = [".", ".", "<", ">", "^", "v"]
    x = 9876543
    for r in range(1, rows - 1):
        for c in range(1, cols - 1):
            x = (x * 1664525 + 1013904223) & 0xFFFFFFFF
            grid[r][c] = chars[x % len(chars)]
    return small, "\n".join("".join(r) for r in grid)


def gen_2023_12():
    small = "\n".join([
        "???.### 1,1,3",
        ".??..??...?##. 1,1,3",
        "?#?#?#?#?#?#?#? 1,3,1,6",
        "????.#...#... 4,1,1",
        "????.######..#####. 1,6,5",
        "?###???????? 3,2,1",
    ])
    # Stress: 120 rows of varied spring patterns
    base = small.splitlines()
    stress = "\n".join(base * 20)
    return small, stress


def gen_2023_25():
    small = "\n".join([
        "jqt: rhn xhk nvd",
        "rsh: frs pzl lsr",
        "xhk: hfx",
        "cmg: qnr nvd lhk bvb",
        "rhn: xhk bvb hfx",
        "bvb: xhk hfx",
        "pzl: lsr hfx nvd",
        "qnr: nvd",
        "ntq: jqt hfx bvb xhk",
        "nvd: lhk",
        "lsr: lhk",
        "rzs: qnr cmg lsr rsh",
        "frs: qnr lhk lsr",
    ])
    # Stress: two dense cliques of 40 nodes each joined by exactly 3 bridge edges
    lines = []
    for side, prefix in [(0, "a"), (1, "b")]:
        for i in range(40):
            nbs = []
            for d in (1, 2, 3, 5, 7):
                j = (i + d) % 40
                if i < j:
                    nbs.append(f"{prefix}{j:02d}")
            if side == 0 and i in (0, 13, 27):
                nbs.append(f"b{i:02d}")
            if nbs:
                lines.append(f"{prefix}{i:02d}: " + " ".join(nbs))
    return small, "\n".join(lines)


def gen_2024_21():
    small = "\n".join(["029A", "980A", "179A", "456A", "379A"])
    stress = "\n".join(["029A", "980A", "179A", "456A", "379A", "140A", "805A", "638A", "964A", "341A"] * 10)
    return small, stress


def gen_2024_24():
    # Build a valid 10-bit (small) and 45-bit (stress) ripple-carry adder with 4 swapped output pairs
    def make_adder(bits, swaps):
        lines = []
        for i in range(bits):
            lines.append(f"x{i:02d}: {i & 1}")
            lines.append(f"y{i:02d}: {(i >> 1) & 1}")
        lines.append("")
        gates = []
        # Half adder bit 0
        gates.append((f"x00", "XOR", f"y00", "z00"))
        gates.append((f"x00", "AND", f"y00", "c00"))
        for i in range(1, bits):
            p = f"p{i:02d}"
            g = f"g{i:02d}"
            t = f"t{i:02d}"
            c_prev = f"c{i-1:02d}"
            c_cur = f"c{i:02d}" if i < bits - 1 else f"z{bits:02d}"
            gates.append((f"x{i:02d}", "XOR", f"y{i:02d}", p))
            gates.append((f"x{i:02d}", "AND", f"y{i:02d}", g))
            gates.append((p, "XOR", c_prev, f"z{i:02d}"))
            gates.append((p, "AND", c_prev, t))
            gates.append((g, "OR", t, c_cur))

        swap_map = {}
        for a, b in swaps:
            swap_map[a] = b
            swap_map[b] = a
        for a, op, b, out in gates:
            out2 = swap_map.get(out, out)
            lines.append(f"{a} {op} {b} -> {out2}")
        return "\n".join(lines)

    small = make_adder(6, [("z01", "g01"), ("z03", "c03"), ("p02", "g02"), ("t04", "z04")])
    stress = make_adder(45, [("z05", "g05"), ("z14", "c14"), ("p22", "g22"), ("t35", "z35")])
    return small, stress


GENERATORS = {
    "2015-22": gen_2015_22,
    "2016-11": gen_2016_11,
    "2017-18": gen_2017_18,
    "2018-23": gen_2018_23,
    "2019-18": gen_2019_18,
    "2020-20": gen_2020_20,
    "2021-19": gen_2021_19,
    "2021-23": gen_2021_23,
    "2022-16": gen_2022_16,
    "2022-17": gen_2022_17,
    "2022-24": gen_2022_24,
    "2023-12": gen_2023_12,
    "2023-25": gen_2023_25,
    "2024-21": gen_2024_21,
    "2024-24": gen_2024_24,
}


def main():
    manifest = {}
    for slug, fn in GENERATORS.items():
        small, stress = fn()
        manifest[slug] = {
            "small": write_fixture(slug, "small", small),
            "stress": write_fixture(slug, "stress", stress),
        }
    (ROOT / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(f"Generated {len(manifest)} fixture pairs in {FIXTURES}")


if __name__ == "__main__":
    main()
