// Bellman-Ford Shortest Paths
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const n = Number(lines[0].trim());
    const eu = [];
    const ev = [];
    const ew = [];
    for (let i = 1; i < lines.length; i++) {
        const p = lines[i].trim().split(" ");
        eu.push(Number(p[0]));
        ev.push(Number(p[1]));
        ew.push(Number(p[2]));
    }
    return [n, eu, ev, ew];
}

function solve(data) {
    const n = data[0];
    const eu = data[1];
    const ev = data[2];
    const ew = data[3];
    const m = eu.length;
    const dist = new Array(n).fill(Infinity);
    dist[0] = 0;

    for (let iter = 0; iter < n - 1; iter++) {
        let changed = false;
        for (let i = 0; i < m; i++) {
            const u = eu[i];
            if (dist[u] === Infinity) continue;
            const nd = dist[u] + ew[i];
            const v = ev[i];
            if (nd < dist[v]) {
                dist[v] = nd;
                changed = true;
            }
        }
        if (!changed) break;
    }

    let sum = 0;
    for (let i = 0; i < n; i++) {
        if (dist[i] < Infinity) sum += dist[i];
    }
    return sum;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
