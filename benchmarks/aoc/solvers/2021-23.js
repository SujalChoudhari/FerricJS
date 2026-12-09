// Advent of Code 2021 Day 23, Part 2: Amphipod
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const row2 = lines[2];
    const row3 = lines[3];
    const cols = [3, 5, 7, 9];
    const extra1 = [4, 3, 2, 1]; // D, C, B, A
    const extra2 = [4, 2, 1, 3]; // D, B, A, C
    const state = new Array(27).fill(0);
    // 0..10 = hallway, 11..26 = 4 rooms of depth 4 (room r depth d -> 11 + r*4 + d)
    for (let r = 0; r < 4; r++) {
        const cTop = row2.charCodeAt(cols[r]) - 64;
        const cBot = row3.charCodeAt(cols[r]) - 64;
        state[11 + r * 4 + 0] = cTop;
        state[11 + r * 4 + 1] = extra1[r];
        state[11 + r * 4 + 2] = extra2[r];
        state[11 + r * 4 + 3] = cBot;
    }
    return state;
}

function heapPush(heap, node) {
    heap.push(node);
    let idx = heap.length - 1;
    while (idx > 0) {
        const parent = (idx - 1) >> 1;
        if (heap[parent][0] <= heap[idx][0]) break;
        const tmp = heap[parent];
        heap[parent] = heap[idx];
        heap[idx] = tmp;
        idx = parent;
    }
}

function heapPop(heap) {
    const top = heap[0];
    const last = heap.pop();
    if (heap.length > 0) {
        heap[0] = last;
        let idx = 0;
        const len = heap.length;
        while (true) {
            const left = idx * 2 + 1;
            const right = left + 1;
            let smallest = idx;
            if (left < len && heap[left][0] < heap[smallest][0]) smallest = left;
            if (right < len && heap[right][0] < heap[smallest][0]) smallest = right;
            if (smallest === idx) break;
            const tmp = heap[idx];
            heap[idx] = heap[smallest];
            heap[smallest] = tmp;
            idx = smallest;
        }
    }
    return top;
}

function stateKey(s) {
    let k = "";
    for (let i = 0; i < 27; i++) {
        k += String(s[i]);
    }
    return k;
}

function isGoal(s) {
    for (let r = 0; r < 4; r++) {
        const target = r + 1;
        for (let d = 0; d < 4; d++) {
            if (s[11 + r * 4 + d] !== target) return false;
        }
    }
    return true;
}

function solve(initState) {
    const roomHall = [2, 4, 6, 8];
    const hallStops = [0, 1, 3, 5, 7, 9, 10];
    const stepCost = [0, 1, 10, 100, 1000];

    const heap = [[0, initState]];
    const dist = {};
    dist[stateKey(initState)] = 0;

    while (heap.length > 0) {
        const cur = heapPop(heap);
        const cost = cur[0];
        const s = cur[1];
        if (isGoal(s)) return cost;
        const k = stateKey(s);
        if (dist[k] !== undefined && dist[k] < cost) continue;

        // 1. Move from hallway to target room if possible
        for (let hi = 0; hi < hallStops.length; hi++) {
            const h = hallStops[hi];
            const amp = s[h];
            if (amp === 0) continue;
            const targetRoom = amp - 1;
            const door = roomHall[targetRoom];
            let clear = true;
            const lo = h < door ? h + 1 : door;
            const hiBound = h < door ? door : h - 1;
            for (let p = lo; p <= hiBound; p++) {
                if (s[p] !== 0) {
                    clear = false;
                    break;
                }
            }
            if (!clear) continue;

            let destDepth = -1;
            let roomOk = true;
            for (let d = 3; d >= 0; d--) {
                const v = s[11 + targetRoom * 4 + d];
                if (v === 0) {
                    if (destDepth === -1) destDepth = d;
                } else if (v !== amp) {
                    roomOk = false;
                    break;
                }
            }
            if (!roomOk || destDepth === -1) continue;

            const steps = Math.abs(h - door) + destDepth + 1;
            const nCost = cost + steps * stepCost[amp];
            const ns = s.slice();
            ns[h] = 0;
            ns[11 + targetRoom * 4 + destDepth] = amp;
            const nk = stateKey(ns);
            if (dist[nk] === undefined || dist[nk] > nCost) {
                dist[nk] = nCost;
                heapPush(heap, [nCost, ns]);
            }
        }

        // 2. Move top amphipod from each room to hallway
        for (let r = 0; r < 4; r++) {
            let topDepth = -1;
            let hasForeign = false;
            for (let d = 0; d < 4; d++) {
                const v = s[11 + r * 4 + d];
                if (v !== 0) {
                    if (topDepth === -1) topDepth = d;
                    if (v !== r + 1) hasForeign = true;
                }
            }
            if (topDepth === -1 || !hasForeign) continue;
            const amp = s[11 + r * 4 + topDepth];
            const door = roomHall[r];

            for (let hi = 0; hi < hallStops.length; hi++) {
                const h = hallStops[hi];
                let clear = true;
                const lo = h < door ? h : door + 1;
                const hiBound = h < door ? door - 1 : h;
                for (let p = lo; p <= hiBound; p++) {
                    if (s[p] !== 0) {
                        clear = false;
                        break;
                    }
                }
                if (!clear) continue;
                const steps = topDepth + 1 + Math.abs(h - door);
                const nCost = cost + steps * stepCost[amp];
                const ns = s.slice();
                ns[11 + r * 4 + topDepth] = 0;
                ns[h] = amp;
                const nk = stateKey(ns);
                if (dist[nk] === undefined || dist[nk] > nCost) {
                    dist[nk] = nCost;
                    heapPush(heap, [nCost, ns]);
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
