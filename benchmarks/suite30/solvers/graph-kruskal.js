// Kruskal Minimum Spanning Tree (quicksort + Union-Find with path compression)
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

function sortEdges(lo, hi, order, ew) {
    if (lo >= hi) return;
    const pivot = ew[order[(lo + hi) >> 1]];
    let i = lo;
    let j = hi;
    while (i <= j) {
        while (ew[order[i]] < pivot) i++;
        while (ew[order[j]] > pivot) j--;
        if (i <= j) {
            const tmp = order[i];
            order[i] = order[j];
            order[j] = tmp;
            i++;
            j--;
        }
    }
    if (lo < j) sortEdges(lo, j, order, ew);
    if (i < hi) sortEdges(i, hi, order, ew);
}

function findRoot(parent, x) {
    let r = x;
    while (parent[r] !== r) r = parent[r];
    let cur = x;
    while (cur !== r) {
        const nxt = parent[cur];
        parent[cur] = r;
        cur = nxt;
    }
    return r;
}

function solve(data) {
    const n = data[0];
    const eu = data[1];
    const ev = data[2];
    const ew = data[3];
    const m = eu.length;
    const order = new Array(m).fill(0);
    for (let i = 0; i < m; i++) order[i] = i;
    if (m > 1) sortEdges(0, m - 1, order, ew);

    const parent = new Array(n).fill(0);
    const rank = new Array(n).fill(0);
    for (let i = 0; i < n; i++) parent[i] = i;

    let total = 0;
    let count = 0;
    for (let i = 0; i < m; i++) {
        const idx = order[i];
        const ru = findRoot(parent, eu[idx]);
        const rv = findRoot(parent, ev[idx]);
        if (ru !== rv) {
            if (rank[ru] < rank[rv]) parent[ru] = rv;
            else if (rank[ru] > rank[rv]) parent[rv] = ru;
            else { parent[rv] = ru; rank[ru]++; }
            total += ew[idx];
            count++;
            if (count === n - 1) break;
        }
    }
    return total;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
