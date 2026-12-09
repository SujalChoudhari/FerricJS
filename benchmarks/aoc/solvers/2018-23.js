// Advent of Code 2018 Day 23, Part 2: Experimental Emergency Teleportation
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const bots = [];
    for (let i = 0; i < lines.length; i++) {
        const line = lines[i].trim();
        const lt = line.indexOf("<");
        const gt = line.indexOf(">");
        const coords = line.slice(lt + 1, gt).split(",");
        const rIdx = line.indexOf("r=");
        const r = Number(line.slice(rIdx + 2));
        bots.push([Number(coords[0]), Number(coords[1]), Number(coords[2]), r]);
    }
    return bots;
}

function cmpNode(a, b) {
    if (a[0] !== b[0]) return a[0] > b[0]; // higher count first
    if (a[1] !== b[1]) return a[1] < b[1]; // smaller dist to origin first
    return a[2] < b[2]; // smaller box size first
}

function pqPush(heap, node) {
    heap.push(node);
    let idx = heap.length - 1;
    while (idx > 0) {
        const parent = (idx - 1) >> 1;
        if (cmpNode(heap[parent], heap[idx])) break;
        const tmp = heap[parent];
        heap[parent] = heap[idx];
        heap[idx] = tmp;
        idx = parent;
    }
}

function pqPop(heap) {
    const top = heap[0];
    const last = heap.pop();
    if (heap.length > 0) {
        heap[0] = last;
        let idx = 0;
        const len = heap.length;
        while (true) {
            const left = idx * 2 + 1;
            const right = left + 1;
            let best = idx;
            if (left < len && cmpNode(heap[left], heap[best])) best = left;
            if (right < len && cmpNode(heap[right], heap[best])) best = right;
            if (best === idx) break;
            const tmp = heap[idx];
            heap[idx] = heap[best];
            heap[best] = tmp;
            idx = best;
        }
    }
    return top;
}

function countInBox(bots, x0, y0, z0, size) {
    const x1 = x0 + size - 1;
    const y1 = y0 + size - 1;
    const z1 = z0 + size - 1;
    let count = 0;
    for (let i = 0; i < bots.length; i++) {
        const b = bots[i];
        let d = 0;
        if (b[0] < x0) d += x0 - b[0];
        else if (b[0] > x1) d += b[0] - x1;
        if (b[1] < y0) d += y0 - b[1];
        else if (b[1] > y1) d += b[1] - y1;
        if (b[2] < z0) d += z0 - b[2];
        else if (b[2] > z1) d += b[2] - z1;
        if (d <= b[3]) count++;
    }
    return count;
}

function boxDistOrigin(x0, y0, z0, size) {
    const x1 = x0 + size - 1;
    const y1 = y0 + size - 1;
    const z1 = z0 + size - 1;
    let d = 0;
    if (0 < x0) d += x0; else if (0 > x1) d += -x1;
    if (0 < y0) d += y0; else if (0 > y1) d += -y1;
    if (0 < z0) d += z0; else if (0 > z1) d += -z1;
    return d;
}

function solve(bots) {
    let maxCoord = 1;
    for (let i = 0; i < bots.length; i++) {
        const b = bots[i];
        const ax = Math.abs(b[0]) + b[3];
        const ay = Math.abs(b[1]) + b[3];
        const az = Math.abs(b[2]) + b[3];
        if (ax > maxCoord) maxCoord = ax;
        if (ay > maxCoord) maxCoord = ay;
        if (az > maxCoord) maxCoord = az;
    }
    let size = 1;
    while (size < maxCoord * 2) size *= 2;
    const half = size / 2;

    const heap = [[bots.length, 0, size, -half, -half, -half]];
    while (heap.length > 0) {
        const cur = pqPop(heap);
        const boxSize = cur[2];
        if (boxSize === 1) return cur[1];
        const nextSize = boxSize / 2;
        const bx = cur[3];
        const by = cur[4];
        const bz = cur[5];
        for (let dx = 0; dx < 2; dx++) {
            for (let dy = 0; dy < 2; dy++) {
                for (let dz = 0; dz < 2; dz++) {
                    const nx = bx + dx * nextSize;
                    const ny = by + dy * nextSize;
                    const nz = bz + dz * nextSize;
                    const cnt = countInBox(bots, nx, ny, nz, nextSize);
                    if (cnt > 0) {
                        pqPush(heap, [cnt, boxDistOrigin(nx, ny, nz, nextSize), nextSize, nx, ny, nz]);
                    }
                }
            }
        }
    }
    return 0;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
