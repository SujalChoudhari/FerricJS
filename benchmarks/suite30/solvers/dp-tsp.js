// Traveling Salesman Problem (Held-Karp Bitmask DP)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const n = lines.length;
    const flat = [];
    for (let i = 0; i < n; i++) {
        const parts = lines[i].trim().split(" ");
        for (let j = 0; j < n; j++) {
            flat.push(Number(parts[j]));
        }
    }
    return [n, flat];
}

function solve(data) {
    const n = data[0];
    const dist = data[1];
    const masks = 1 << n;
    const dp = new Array(masks * n).fill(Infinity);
    dp[1 * n + 0] = 0;

    for (let mask = 1; mask < masks; mask += 2) {
        for (let u = 0; u < n; u++) {
            const cur = dp[mask * n + u];
            if (cur === Infinity) continue;
            for (let v = 1; v < n; v++) {
                const bit = 1 << v;
                if ((mask & bit) !== 0) continue;
                const nMask = mask | bit;
                const cand = cur + dist[u * n + v];
                const idx = nMask * n + v;
                if (cand < dp[idx]) dp[idx] = cand;
            }
        }
    }

    const full = masks - 1;
    let best = Infinity;
    for (let u = 1; u < n; u++) {
        const cand = dp[full * n + u] + dist[u * n + 0];
        if (cand < best) best = cand;
    }
    return best;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
