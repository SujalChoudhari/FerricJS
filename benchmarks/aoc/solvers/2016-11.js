// Advent of Code 2016 Day 11, Part 2: Radioisotope Thermoelectric Generators
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const elemIndex = {};
    let elemCount = 0;
    const genFloor = [];
    const chipFloor = [];

    for (let floor = 0; floor < lines.length; floor++) {
        const line = lines[floor];
        const words = line.replaceAll(",", "").replaceAll(".", "").split(" ");
        for (let i = 0; i < words.length; i++) {
            const w = words[i];
            if (w === "generator" && i > 0) {
                const name = words[i - 1];
                if (elemIndex[name] === undefined) {
                    elemIndex[name] = elemCount++;
                    genFloor.push(0);
                    chipFloor.push(0);
                }
                genFloor[elemIndex[name]] = floor;
            } else if (w === "microchip" && i > 0) {
                const rawName = words[i - 1];
                const dash = rawName.indexOf("-compatible");
                const name = dash >= 0 ? rawName.slice(0, dash) : rawName;
                if (elemIndex[name] === undefined) {
                    elemIndex[name] = elemCount++;
                    genFloor.push(0);
                    chipFloor.push(0);
                }
                chipFloor[elemIndex[name]] = floor;
            }
        }
    }
    // Part 2 adds elerium and dilithium pairs on floor 0
    genFloor.push(0);
    chipFloor.push(0);
    genFloor.push(0);
    chipFloor.push(0);
    return [genFloor, chipFloor];
}

function encodeState(elev, gens, chips) {
    const n = gens.length;
    const pairs = [];
    for (let i = 0; i < n; i++) {
        pairs.push(gens[i] * 4 + chips[i]);
    }
    // Insertion sort small array
    for (let i = 1; i < n; i++) {
        const v = pairs[i];
        let j = i - 1;
        while (j >= 0 && pairs[j] > v) {
            pairs[j + 1] = pairs[j];
            j--;
        }
        pairs[j + 1] = v;
    }
    let code = elev;
    for (let i = 0; i < n; i++) {
        code = code * 16 + pairs[i];
    }
    return code;
}

function isValidFloor(gens, chips) {
    const n = gens.length;
    let genMask = 0;
    for (let i = 0; i < n; i++) {
        genMask |= 1 << gens[i];
    }
    for (let i = 0; i < n; i++) {
        const cf = chips[i];
        if (gens[i] !== cf && (genMask & (1 << cf)) !== 0) {
            return false;
        }
    }
    return true;
}

function solve(input) {
    const initGens = input[0];
    const initChips = input[1];
    const n = initGens.length;
    const targetCode = encodeState(3, new Array(n).fill(3), new Array(n).fill(3));
    const initCode = encodeState(0, initGens, initChips);
    if (initCode === targetCode) return 0;

    const visited = {};
    visited[String(initCode)] = true;
    const qElev = [0];
    const qGens = [initGens];
    const qChips = [initChips];
    const qSteps = [0];
    let head = 0;

    while (head < qSteps.length) {
        const elev = qElev[head];
        const gens = qGens[head];
        const chips = qChips[head];
        const steps = qSteps[head];
        head++;

        // Collect items on current floor: 0..n-1 = gen, n..2n-1 = chip
        const items = [];
        for (let i = 0; i < n; i++) {
            if (gens[i] === elev) items.push(i);
            if (chips[i] === elev) items.push(n + i);
        }

        const dirs = [];
        if (elev < 3) dirs.push(elev + 1);
        if (elev > 0) {
            let belowEmpty = true;
            for (let i = 0; i < n; i++) {
                if (gens[i] < elev || chips[i] < elev) {
                    belowEmpty = false;
                    break;
                }
            }
            if (!belowEmpty) dirs.push(elev - 1);
        }

        for (let d = 0; d < dirs.length; d++) {
            const nextFloor = dirs[d];
            const goingUp = nextFloor > elev;
            let movedTwoUp = false;

            if (goingUp) {
                for (let a = 0; a < items.length; a++) {
                    for (let b = a + 1; b < items.length; b++) {
                        const ng = gens.slice();
                        const nc = chips.slice();
                        const ia = items[a];
                        const ib = items[b];
                        if (ia < n) ng[ia] = nextFloor; else nc[ia - n] = nextFloor;
                        if (ib < n) ng[ib] = nextFloor; else nc[ib - n] = nextFloor;
                        if (!isValidFloor(ng, nc)) continue;
                        movedTwoUp = true;
                        const code = encodeState(nextFloor, ng, nc);
                        if (code === targetCode) return steps + 1;
                        const k = String(code);
                        if (visited[k] === undefined) {
                            visited[k] = true;
                            qElev.push(nextFloor);
                            qGens.push(ng);
                            qChips.push(nc);
                            qSteps.push(steps + 1);
                        }
                    }
                }
            }

            if (goingUp && movedTwoUp) continue;

            for (let a = 0; a < items.length; a++) {
                const ng = gens.slice();
                const nc = chips.slice();
                const ia = items[a];
                if (ia < n) ng[ia] = nextFloor; else nc[ia - n] = nextFloor;
                if (!isValidFloor(ng, nc)) continue;
                const code = encodeState(nextFloor, ng, nc);
                if (code === targetCode) return steps + 1;
                const k = String(code);
                if (visited[k] === undefined) {
                    visited[k] = true;
                    qElev.push(nextFloor);
                    qGens.push(ng);
                    qChips.push(nc);
                    qSteps.push(steps + 1);
                }
            }

            if (!goingUp) {
                // Also allow moving 2 down if needed
                for (let a = 0; a < items.length; a++) {
                    for (let b = a + 1; b < items.length; b++) {
                        const ng = gens.slice();
                        const nc = chips.slice();
                        const ia = items[a];
                        const ib = items[b];
                        if (ia < n) ng[ia] = nextFloor; else nc[ia - n] = nextFloor;
                        if (ib < n) ng[ib] = nextFloor; else nc[ib - n] = nextFloor;
                        if (!isValidFloor(ng, nc)) continue;
                        const code = encodeState(nextFloor, ng, nc);
                        if (code === targetCode) return steps + 1;
                        const k = String(code);
                        if (visited[k] === undefined) {
                            visited[k] = true;
                            qElev.push(nextFloor);
                            qGens.push(ng);
                            qChips.push(nc);
                            qSteps.push(steps + 1);
                        }
                    }
                }
            }
        }
    }
    return -1;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
