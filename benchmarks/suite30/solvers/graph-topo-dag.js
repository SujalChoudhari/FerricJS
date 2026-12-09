// DAG Longest Path (Kahn topological sort + DP)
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
    const head = new Array(n).fill(-1);
    const next = new Array(m).fill(-1);
    const indeg = new Array(n).fill(0);

    for (let i = 0; i < m; i++) {
        const u = eu[i];
        const v = ev[i];
        next[i] = head[u];
        head[u] = i;
        indeg[v]++;
    }

    const q = [];
    for (let i = 0; i < n; i++) {
        if (indeg[i] === 0) q.push(i);
    }

    const dp = new Array(n).fill(0);
    let qh = 0;
    let best = 0;
    while (qh < q.length) {
        const u = q[qh++];
        if (dp[u] > best) best = dp[u];
        let e = head[u];
        while (e !== -1) {
            const v = ev[e];
            const cand = dp[u] + ew[e];
            if (cand > dp[v]) dp[v] = cand;
            indeg[v]--;
            if (indeg[v] === 0) q.push(v);
            e = next[e];
        }
    }
    return best;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
