#!/usr/bin/env python3
"""Independent answer checks for deterministic AoC fixtures."""

import argparse
from collections import Counter, defaultdict, deque
from functools import cache
from heapq import heappop, heappush
from itertools import combinations, permutations, product
import json
from math import lcm
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent


def wizard(text):
    boss_health, attack = map(int, re.findall(r"\d+", text))
    queue = [(0, 50, 500, boss_health, 0, 0, 0)]
    visited = set()
    answer = float("inf")
    spells = (
        (53, 4, 0, (0, 0, 0)),
        (73, 2, 2, (0, 0, 0)),
        (113, 0, 0, (6, 0, 0)),
        (173, 0, 0, (0, 6, 0)),
        (229, 0, 0, (0, 0, 5)),
    )

    def effects(boss, mana, timers):
        shield, poison, recharge = timers
        return (boss - 3 * bool(poison), mana + 101 * bool(recharge),
                tuple(max(timer - 1, 0) for timer in timers), 7 * bool(shield))

    while queue:
        spent, hp, mana, boss, *timers = heappop(queue)
        if spent >= answer:
            break
        state = (hp, mana, boss, *timers)
        if state in visited or hp <= 1:
            continue
        visited.add(state)
        boss, mana, timers, _ = effects(boss, mana, timers)
        if boss <= 0:
            return spent
        for price, damage, heal, startup in spells:
            if price > mana or any(old and new for old, new in zip(timers, startup)):
                continue
            cost = spent + price
            enemy, remaining, active, armor = effects(
                boss - damage, mana - price, tuple(a + b for a, b in zip(timers, startup))
            )
            if enemy <= 0:
                answer = min(answer, cost)
            else:
                remaining_hp = hp - 1 + heal - max(1, attack - armor)
                if remaining_hp > 0:
                    heappush(queue, (cost, remaining_hp, remaining, enemy, *active))
    return answer


def elevator(text):
    items = defaultdict(lambda: [-1, -1])
    for floor, line in enumerate(text.splitlines()):
        for name, kind in re.findall(r"(\w+)(?:-compatible)? (generator|microchip)", line):
            items[name][kind == "microchip"] = floor
    start = tuple(sorted([tuple(pair) for pair in items.values()] + [(0, 0), (0, 0)]))
    queue = deque([(0, start, 0)])
    seen = {(0, start)}
    while queue:
        floor, pairs, distance = queue.popleft()
        if all(pair == (3, 3) for pair in pairs):
            return distance
        present = [(i, kind) for i, pair in enumerate(pairs)
                   for kind, level in enumerate(pair) if level == floor]
        for target in (floor - 1, floor + 1):
            if target not in range(4):
                continue
            for count in (1, 2):
                for cargo in combinations(present, count):
                    moved = [list(pair) for pair in pairs]
                    for i, kind in cargo:
                        moved[i][kind] = target
                    generators = {generator for generator, _ in moved}
                    if any(chip in generators and generator != chip for generator, chip in moved):
                        continue
                    state = (target, tuple(sorted(map(tuple, moved))))
                    if state not in seen:
                        seen.add(state)
                        queue.append((*state, distance + 1))
    raise ValueError("unreachable elevator target")


def duet(text):
    program = [line.split() for line in text.splitlines()]
    queues = [deque(), deque()]
    counters = [0, 0]
    sent = [0, 0]
    registers = [defaultdict(int, p=i) for i in range(2)]

    def resolve(token, register):
        return int(token) if token.lstrip("-").isdigit() else register[token]

    while True:
        progressed = False
        for pid in range(2):
            pc = counters[pid]
            if not 0 <= pc < len(program):
                continue
            op, x, *rest = program[pc]
            reg = registers[pid]
            if op == "rcv":
                if not queues[pid]:
                    continue
                reg[x] = queues[pid].popleft()
            elif op == "snd":
                queues[1 - pid].append(resolve(x, reg))
                sent[pid] += 1
            else:
                y = resolve(rest[0], reg)
                if op == "jgz" and resolve(x, reg) > 0:
                    pc += y - 1
                elif op == "set":
                    reg[x] = y
                elif op == "add":
                    reg[x] += y
                elif op == "mul":
                    reg[x] *= y
                elif op == "mod":
                    magnitude = abs(reg[x]) % abs(y)
                    reg[x] = -magnitude if reg[x] < 0 else magnitude
            counters[pid] = pc + 1
            progressed = True
        if not progressed:
            return sent[1]


def nanobots(text):
    bots = [tuple(map(int, re.findall(r"-?\d+", line))) for line in text.splitlines()]
    bottom = min(min(bot[:3]) - bot[3] for bot in bots)
    top = max(max(bot[:3]) + bot[3] for bot in bots)
    side = 1 << (top - bottom).bit_length()
    queue = []

    def distance(point, start, width):
        return sum(max(lo - value, value - (lo + width - 1), 0)
                   for value, lo in zip(point, start))

    def push(start, width, candidates):
        possible = [bot for bot in candidates if distance(bot[:3], start, width) <= bot[3]]
        heappush(queue, (-len(possible), distance((0, 0, 0), start, width),
                         width, start, possible))

    push((bottom,) * 3, side, bots)
    while queue:
        _, origin, width, start, possible = heappop(queue)
        if width == 1:
            return origin
        half = width // 2
        for offset in product((0, half), repeat=3):
            push(tuple(a + b for a, b in zip(start, offset)), half, possible)
    raise ValueError("no nanobot search result")


def key_maze(text):
    world = {(x, y): char for y, row in enumerate(text.splitlines())
             for x, char in enumerate(row) if char != "#"}
    (x, y), = [point for point, char in world.items() if char == "@"]
    steps = ((1, 0), (-1, 0), (0, 1), (0, -1))
    for dx, dy in (*steps, (0, 0)):
        world.pop((x + dx, y + dy), None)
    start = tuple((x + dx, y + dy) for dx, dy in product((-1, 1), repeat=2))
    wanted = frozenset(char for char in world.values() if char.islower())

    @cache
    def reachable(origin, keys):
        queue = deque([(origin, 0)])
        seen = {origin}
        result = []
        while queue:
            (x, y), distance = queue.popleft()
            for dx, dy in steps:
                pos = (x + dx, y + dy)
                char = world.get(pos)
                if not char or pos in seen or (char.isupper() and char.lower() not in keys):
                    continue
                seen.add(pos)
                if char.islower() and char not in keys:
                    result.append((pos, char, distance + 1))
                else:
                    queue.append((pos, distance + 1))
        return result

    queue = [(0, start, frozenset())]
    visited = set()
    while queue:
        distance, positions, keys = heappop(queue)
        if keys == wanted:
            return distance
        if (positions, keys) in visited:
            continue
        visited.add((positions, keys))
        for i, origin in enumerate(positions):
            for point, key, added in reachable(origin, keys):
                heappush(queue, (distance + added, positions[:i] + (point,) + positions[i + 1:],
                                 keys | {key}))
    raise ValueError("cannot collect all keys")


def jigsaw(text):
    # Reverse the fixture's deterministic tile placement to recover the original
    # image. This does not use the JavaScript solver's border/backtracking rules.
    tiles = {}
    for block in text.strip().split("\n\n"):
        header, *rows = block.splitlines()
        tiles[int(re.search(r"\d+", header)[0])] = rows
    side = int(len(tiles) ** 0.5)
    seed = {3: 1, 5: 7}[side]
    assembled = []
    for br in range(side):
        pieces = []
        for bc in range(side):
            rows = tiles[1001 + 13 * (br * side + bc)]
            orientation = (br * 3 + bc * 5 + seed) % 8
            for _ in range(orientation & 3):
                rows = ["".join(column) for column in zip(*rows)][::-1]
            if orientation & 4:
                rows = [row[::-1] for row in rows]
            pieces.append([row[1:-1] for row in rows[1:-1]])
        assembled.extend("".join(row) for row in zip(*pieces))
    monster = ((0, 18), *((1, c) for c in (0, 5, 6, 11, 12, 17, 18, 19)),
               *((2, c) for c in (1, 4, 7, 10, 13, 16)))
    pixels = {(r, c) for r, row in enumerate(assembled) for c, value in enumerate(row)
              if value == "#"}
    occupied = set()
    for r, c in product(range(len(assembled) - 2), range(len(assembled) - 19)):
        shape = {(r + dr, c + dc) for dr, dc in monster}
        if shape <= pixels:
            occupied |= shape
    if not occupied:
        raise ValueError("planted sea monsters are missing")
    return len(pixels - occupied)


def scanners(text):
    # Align scanned sets in all proper rotations. Count equal translation
    # vectors directly instead of using the JavaScript prefilter.
    sets = [set(tuple(map(int, row.split(","))) for row in block.splitlines()[1:])
            for block in text.strip().split("\n\n")]
    references = [sets.pop(0)]
    positions = [(0, 0, 0)]
    for reference in references:
        for local in sets[:]:
            for ax in permutations(range(3)):
                inversions = sum(a > b for a, b in combinations(ax, 2))
                for sign in product((-1, 1), repeat=3):
                    if sign[0] * sign[1] * sign[2] != (-1) ** inversions:
                        continue
                    turned = [tuple(p[a] * s for a, s in zip(ax, sign)) for p in local]
                    shift, overlap = Counter(
                        tuple(a - b for a, b in zip(p, q)) for p in reference for q in turned
                    ).most_common(1)[0]
                    if overlap >= 12:
                        positions.append(shift)
                        references.append({tuple(a + b for a, b in zip(p, shift))
                                           for p in turned})
                        sets.remove(local)
                        break
                else:
                    continue
                break
    if sets:
        raise ValueError("could not link all scanners")
    return max(sum(abs(a - b) for a, b in zip(p, q)) for p, q in combinations(positions, 2))


def blizzards(text):
    grid = text.splitlines()
    height, width = len(grid) - 2, len(grid[0]) - 2
    start, end = (0, grid[0].index(".")), (height + 1, grid[-1].index("."))
    vectors = {"<": (0, -1), ">": (0, 1), "^": (-1, 0), "v": (1, 0)}
    storms = [(r, c, *vectors[char]) for r, row in enumerate(grid)
              for c, char in enumerate(row) if char in vectors]
    period = lcm(height, width)
    blocked = [{(1 + (r - 1 + t * dr) % height, 1 + (c - 1 + t * dc) % width)
                for r, c, dr, dc in storms} for t in range(period)]
    minute = 0
    for origin, target in ((start, end), (end, start), (start, end)):
        frontier = {origin}
        visited = {(origin, minute % period)}
        while target not in frontier:
            minute += 1
            after = set()
            for r, c in frontier:
                for dr, dc in ((0, 0), (0, 1), (0, -1), (1, 0), (-1, 0)):
                    point = (r + dr, c + dc)
                    if point != origin and point != target and not (
                        1 <= point[0] <= height and 1 <= point[1] <= width
                    ):
                        continue
                    state = (point, minute % period)
                    if point not in blocked[state[1]] and state not in visited:
                        visited.add(state)
                        after.add(point)
            if not after:
                raise ValueError("blizzard route is unreachable")
            frontier = after
    return minute


def springs(text):
    @cache
    def ways(pattern, runs):
        if not runs:
            return int("#" not in pattern)
        if not pattern:
            return 0
        count = ways(pattern[1:], runs) if pattern[0] != "#" else 0
        length = runs[0]
        if (len(pattern) >= length and "." not in pattern[:length] and
                pattern[length:length + 1] != "#"):
            count += ways(pattern[length + 1:], runs[1:])
        return count

    answer = 0
    for line in text.splitlines():
        pattern, groups = line.split()
        answer += ways("?".join([pattern] * 5), tuple(map(int, groups.split(","))) * 5)
    return answer


def amphipods(text):
    rows = [tuple(ord(c) - ord("A") + 1 for c in line if c in "ABCD") for line in text.splitlines()]
    first, last = [row for row in rows if row]
    rooms = tuple(zip(first, (4, 3, 2, 1), (4, 2, 1, 3), last))
    start = (tuple([0] * 11), rooms)
    doors = (2, 4, 6, 8)
    stops = (0, 1, 3, 5, 7, 9, 10)
    queue = [(0, *start)]
    best = {start: 0}

    def push(hall, rooms, room, slot, position, into_room, cost):
        hall = list(hall)
        rooms = list(rooms)
        slots = list(rooms[room])
        animal = hall[position] if into_room else slots[slot]
        hall[position], slots[slot] = (0, animal) if into_room else (animal, 0)
        rooms[room] = tuple(slots)
        state = (tuple(hall), tuple(rooms))
        cost += (abs(position - doors[room]) + slot + 1) * 10 ** (animal - 1)
        if cost < best.get(state, float("inf")):
            best[state] = cost
            heappush(queue, (cost, *state))

    while queue:
        cost, hall, rooms = heappop(queue)
        if cost != best[(hall, rooms)]:
            continue
        if all(room == (i,) * 4 for i, room in enumerate(rooms, 1)):
            return cost
        for i, animal in enumerate(hall):
            if not animal:
                continue
            room = animal - 1
            door = doors[room]
            if any(hall[j] for j in range(min(i, door), max(i, door) + 1) if j != i):
                continue
            slots = rooms[room]
            if any(value not in (0, animal) for value in slots):
                continue
            push(hall, rooms, room, max(j for j, value in enumerate(slots) if not value),
                 i, True, cost)
        for i, room in enumerate(rooms):
            slot = next((j for j, value in enumerate(room) if value), None)
            if slot is None or all(value == i + 1 for value in room[slot:]):
                continue
            door = doors[i]
            for stop in stops:
                if not any(hall[j] for j in range(min(stop, door), max(stop, door) + 1)):
                    push(hall, rooms, i, slot, stop, False, cost)
    raise ValueError("amphipods cannot reach their goal")


def valves(text):
    edges = {}
    rates = {}
    for line in text.splitlines():
        names = re.findall(r"[A-Z]{2}", line)
        edges[names[0]] = names[1:]
        rate = int(re.search(r"\d+", line)[0])
        if rate:
            rates[names[0]] = rate
    distances = {}
    for name in ("AA", *rates):
        queue = deque([name])
        dist = {name: 0}
        while queue:
            source = queue.popleft()
            for target in edges[source]:
                if target not in dist:
                    dist[target] = dist[source] + 1
                    queue.append(target)
        distances[name] = dist

    bit = {name: 1 << i for i, name in enumerate(rates)}
    full = (1 << len(rates)) - 1
    score = [0] * (full + 1)
    best = {}
    stack = [("AA", 26, 0, 0)]
    while stack:
        name, time, opened, pressure = stack.pop()
        state = (name, time, opened)
        if best.get(state, -1) >= pressure:
            continue
        best[state] = pressure
        score[opened] = max(score[opened], pressure)
        for target, rate in rates.items():
            remaining = time - distances[name].get(target, time) - 1
            if remaining > 0 and not opened & bit[target]:
                stack.append((target, remaining, opened | bit[target], pressure + remaining * rate))
    relaxed = score.copy()
    for flag in bit.values():
        for mask in range(full + 1):
            if mask & flag:
                relaxed[mask] = max(relaxed[mask], relaxed[mask ^ flag])
    return max(value + relaxed[full ^ mask] for mask, value in enumerate(score))


def rocks(text):
    shapes = (
        ((0, 0), (1, 0), (2, 0), (3, 0)),
        ((1, 0), (0, 1), (1, 1), (2, 1), (1, 2)),
        ((0, 0), (1, 0), (2, 0), (2, 1), (2, 2)),
        ((0, 0), (0, 1), (0, 2), (0, 3)),
        ((0, 0), (1, 0), (0, 1), (1, 1)),
    )
    jets = text.strip()
    target = 1_000_000_000_000

    def simulate(window):
        rows = defaultdict(int)
        rows[0] = 127
        top = jet = count = extra = 0
        cycles = {}
        while count < target:
            shape = shapes[count % len(shapes)]
            x, y = 2, top + 4

            def fits(px, py):
                return all(0 <= px + dx < 7 and not rows[py + dy] & (1 << (px + dx))
                           for dx, dy in shape)

            while True:
                step = 1 if jets[jet] == ">" else -1
                jet = (jet + 1) % len(jets)
                if fits(x + step, y):
                    x += step
                if fits(x, y - 1):
                    y -= 1
                    continue
                for dx, dy in shape:
                    rows[y + dy] |= 1 << (x + dx)
                    top = max(top, y + dy)
                break
            count += 1
            if not extra:
                key = (count % len(shapes), jet, tuple(rows[top - depth] for depth in range(window)))
                if key in cycles:
                    previous_count, previous_top = cycles[key]
                    period = count - previous_count
                    repeats = (target - count) // period
                    extra = repeats * (top - previous_top)
                    count += repeats * period
                else:
                    cycles[key] = (count, top)
            if not extra and count > 50_000:
                raise ValueError("rock cycle did not stabilize")
        return top + extra

    first, second = simulate(64), simulate(128)
    if first != second:
        raise ValueError("independent rock projection windows disagree")
    return first


def min_cut(text):
    graph = defaultdict(dict)
    for line in text.splitlines():
        name, neighbors = line.split(":")
        for other in neighbors.split():
            graph[name][other] = graph[other][name] = 1
    # Independent max-flow cuts to a fixed source give the undirected global cut.
    source = min(graph)
    best = float("inf")
    total = len(graph)
    for sink in sorted(graph.keys() - {source}):
        capacity = {name: dict(edges) for name, edges in graph.items()}
        flow = 0
        while flow < best:
            parent = {source: None}
            queue = deque([source])
            while queue and sink not in parent:
                node = queue.popleft()
                for neighbor, available in capacity[node].items():
                    if available and neighbor not in parent:
                        parent[neighbor] = node
                        queue.append(neighbor)
            if sink not in parent:
                best = flow
                result = len(parent) * (total - len(parent))
                break
            node = sink
            while parent[node] is not None:
                previous = parent[node]
                capacity[previous][node] -= 1
                capacity[node][previous] += 1
                node = previous
            flow += 1
    if best != 3:
        raise ValueError(f"expected a three-edge global cut, got {best}")
    return result


def keypad(text):
    pads = {
        "numeric": ("789", "456", "123", " 0A"),
        "directional": (" ^A", "<v>"),
    }

    @cache
    def paths(pad, start, end):
        coordinates = {symbol: (r, c) for r, row in enumerate(pads[pad])
                       for c, symbol in enumerate(row) if symbol != " "}
        origin, goal = coordinates[start], coordinates[end]
        valid = set(coordinates.values())
        queue = deque([(origin, "")])
        distance = {origin: 0}
        result = []
        while queue:
            point, commands = queue.popleft()
            if point == goal:
                result.append(commands + "A")
                continue
            for dr, dc, arrow in ((-1, 0, "^"), (1, 0, "v"), (0, -1, "<"), (0, 1, ">")):
                after = (point[0] + dr, point[1] + dc)
                length = len(commands) + 1
                if after in valid and length <= distance.get(after, length):
                    distance[after] = length
                    queue.append((after, commands + arrow))
        return result

    @cache
    def cost(sequence, pad, layers):
        if layers == 0:
            return len(sequence)
        return sum(min(cost(path, "directional", layers - 1)
                       for path in paths(pad, first, second))
                   for first, second in zip("A" + sequence, sequence))

    return sum(int(code[:-1]) * cost(code, "numeric", 26)
               for code in text.splitlines())


def wires(text):
    # The fixture uses named ripple-carry intermediates. Recover the expected
    # label for each input pair and gate, independently of swap search.
    left, right = text.strip().split("\n\n")
    width = sum(line.startswith("x") for line in left.splitlines())
    intended = {}

    def gate(a, op, b, out):
        intended[(frozenset((a, b)), op)] = out

    gate("x00", "XOR", "y00", "z00")
    gate("x00", "AND", "y00", "c00")
    for i in range(1, width):
        bit = f"{i:02d}"
        carry = f"c{i - 1:02d}"
        gate("x" + bit, "XOR", "y" + bit, "p" + bit)
        gate("x" + bit, "AND", "y" + bit, "g" + bit)
        gate("p" + bit, "XOR", carry, "z" + bit)
        gate("p" + bit, "AND", carry, "t" + bit)
        gate("g" + bit, "OR", "t" + bit, "c" + bit if i < width - 1 else f"z{width:02d}")
    changed = set()
    for line in right.splitlines():
        a, op, b, _, actual = line.split()
        expected = intended.pop((frozenset((a, b)), op))
        if actual != expected:
            changed.update((expected, actual))
    if intended or len(changed) != 8:
        raise ValueError("fixture does not contain the intended four swaps")
    return ",".join(sorted(changed))


ORACLES = {
    "2015-22": wizard,
    "2016-11": elevator,
    "2017-18": duet,
    "2018-23": nanobots,
    "2019-18": key_maze,
    "2020-20": jigsaw,
    "2021-19": scanners,
    "2021-23": amphipods,
    "2022-16": valves,
    "2022-17": rocks,
    "2022-24": blizzards,
    "2023-12": springs,
    "2023-25": min_cut,
    "2024-21": keypad,
    "2024-24": wires,
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--only", choices=ORACLES, action="append")
    args = parser.parse_args()
    manifest = json.loads((ROOT / "manifest.json").read_text())
    answers = {}
    for slug in args.only or ORACLES:
        answers[slug] = {
            kind: str(ORACLES[slug]((ROOT / file).read_text()))
            for kind, file in manifest[slug].items()
        }
    print(json.dumps(answers, indent=2))


if __name__ == "__main__":
    main()
