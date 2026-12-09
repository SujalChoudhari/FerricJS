// Advent of Code 2019 Day 18, Part 2: Many-Worlds Interpretation
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const grid = [];
    for (let r = 0; r < lines.length; r++) {
        grid.push(lines[r].trim());
    }
    return grid;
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

function reachableKeys(grid, start, mask, poiR, poiC, keyBit, dr, dc) {
    const rows = grid.length;
    const cols = grid[0].length;
    const visited = new Array(rows * cols).fill(0);
    const qR = [poiR[start]];
    const qC = [poiC[start]];
    const qD = [0];
    const nextKeys = [];
    visited[poiR[start] * cols + poiC[start]] = 1;
    let head = 0;
    while (head < qR.length) {
        const r = qR[head];
        const c = qC[head];
        const distance = qD[head] + 1;
        head++;
        for (let i = 0; i < 4; i++) {
            const nr = r + dr[i];
            const nc = c + dc[i];
            if (nr < 0 || nr >= rows || nc < 0 || nc >= cols) continue;
            const ch = grid[nr][nc];
            const position = nr * cols + nc;
            if (ch === 35 || visited[position] !== 0) continue;
            if (ch >= 65 && ch <= 90 && (mask & (1 << (ch - 65))) === 0) continue;
            visited[position] = 1;
            if (ch >= 97 && ch <= 122 && (mask & (1 << (ch - 97))) === 0) {
                const key = ch - 97;
                nextKeys.push([key, keyBit[key], distance]);
                // Passing through a new key changes the key mask.
                continue;
            }
            qR.push(nr);
            qC.push(nc);
            qD.push(distance);
        }
    }
    return nextKeys;
}

function solve(origGrid) {
    const rows = origGrid.length;
    const cols = origGrid[0].length;
    const grid = [];
    for (let r = 0; r < rows; r++) {
        const rowArr = [];
        for (let c = 0; c < cols; c++) {
            rowArr.push(origGrid[r].charCodeAt(c));
        }
        grid.push(rowArr);
    }

    // Find center '@' and split into 4 robots if single '@'
    let atCount = 0;
    let atR = 0;
    let atC = 0;
    for (let r = 0; r < rows; r++) {
        for (let c = 0; c < cols; c++) {
            if (grid[r][c] === 64) {
                atCount++;
                atR = r;
                atC = c;
            }
        }
    }
    if (atCount === 1) {
        grid[atR - 1][atC - 1] = 64;
        grid[atR - 1][atC] = 35;
        grid[atR - 1][atC + 1] = 64;
        grid[atR][atC - 1] = 35;
        grid[atR][atC] = 35;
        grid[atR][atC + 1] = 35;
        grid[atR + 1][atC - 1] = 64;
        grid[atR + 1][atC] = 35;
        grid[atR + 1][atC + 1] = 64;
    }

    // Collect POIs: 0..3 = robots, 4.. = keys
    const poiR = [0, 0, 0, 0];
    const poiC = [0, 0, 0, 0];
    const keyBit = new Array(26).fill(-1);
    let rIdx = 0;
    let allKeysMask = 0;

    for (let r = 0; r < rows; r++) {
        for (let c = 0; c < cols; c++) {
            const ch = grid[r][c];
            if (ch === 64) {
                poiR[rIdx] = r;
                poiC[rIdx] = c;
                rIdx++;
            } else if (ch >= 97 && ch <= 122) {
                const k = ch - 97;
                allKeysMask |= 1 << k;
                keyBit[k] = poiR.length;
                poiR.push(r);
                poiC.push(c);
            }
        }
    }

    const reachable = {};
    const dr = [-1, 1, 0, 0];
    const dc = [0, 0, -1, 1];

    const heap = [[0, 0, 1, 2, 3, 0]];
    const seen = {};

    while (heap.length > 0) {
        const cur = heapPop(heap);
        const d = cur[0];
        const mask = cur[5];
        if (mask === allKeysMask) return d;
        const p0 = cur[1];
        const p1 = cur[2];
        const p2 = cur[3];
        const p3 = cur[4];
        const skey = p0 + "," + p1 + "," + p2 + "," + p3 + "," + mask;
        if (seen[skey] !== undefined && seen[skey] <= d) continue;
        seen[skey] = d;

        for (let r = 0; r < 4; r++) {
            const pos = cur[1 + r];
            const routeKey = pos + ":" + mask;
            if (reachable[routeKey] === undefined) {
                reachable[routeKey] = reachableKeys(grid, pos, mask, poiR, poiC, keyBit, dr, dc);
            }
            const list = reachable[routeKey];
            for (let i = 0; i < list.length; i++) {
                const e = list[i];
                const keyIdx = e[0];
                const nMask = mask | (1 << keyIdx);
                const np0 = r === 0 ? e[1] : p0;
                const np1 = r === 1 ? e[1] : p1;
                const np2 = r === 2 ? e[1] : p2;
                const np3 = r === 3 ? e[1] : p3;
                const nDist = d + e[2];
                const nk = np0 + "," + np1 + "," + np2 + "," + np3 + "," + nMask;
                if (seen[nk] === undefined || seen[nk] > nDist) {
                    heapPush(heap, [nDist, np0, np1, np2, np3, nMask]);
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
