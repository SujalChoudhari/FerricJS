// Dijkstra Shortest Paths (binary min-heap + CSR adjacency)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const n = Number(lines[0].trim());
    const edgesU = [];
    const edgesV = [];
    const edgesW = [];
    for (let i = 1; i < lines.length; i++) {
        const p = lines[i].trim().split(" ");
        edgesU.push(Number(p[0]));
        edgesV.push(Number(p[1]));
        edgesW.push(Number(p[2]));
    }
    return [n, edgesU, edgesV, edgesW];
}

function solve(data) {
    const n = data[0];
    const eu = data[1];
    const ev = data[2];
    const ew = data[3];
    const head = new Array(n).fill(-1);
    const next = new Array(eu.length).fill(-1);
    for (let i = 0; i < eu.length; i++) {
        const u = eu[i];
        next[i] = head[u];
        head[u] = i;
    }

    const dist = new Array(n).fill(Infinity);
    dist[0] = 0;
    const hDist = [0];
    const hNode = [0];

    while (hDist.length > 0) {
        const d = hDist[0];
        const u = hNode[0];
        const lastD = hDist.pop();
        const lastN = hNode.pop();
        if (hDist.length > 0) {
            hDist[0] = lastD;
            hNode[0] = lastN;
            let idx = 0;
            const len = hDist.length;
            while (true) {
                const l = idx * 2 + 1;
                const r = l + 1;
                let s = idx;
                if (l < len && hDist[l] < hDist[s]) s = l;
                if (r < len && hDist[r] < hDist[s]) s = r;
                if (s === idx) break;
                const td = hDist[idx]; hDist[idx] = hDist[s]; hDist[s] = td;
                const tn = hNode[idx]; hNode[idx] = hNode[s]; hNode[s] = tn;
                idx = s;
            }
        }
        if (d > dist[u]) continue;
        let e = head[u];
        while (e !== -1) {
            const v = ev[e];
            const nd = d + ew[e];
            if (nd < dist[v]) {
                dist[v] = nd;
                hDist.push(nd);
                hNode.push(v);
                let idx = hDist.length - 1;
                while (idx > 0) {
                    const p = (idx - 1) >> 1;
                    if (hDist[p] <= hDist[idx]) break;
                    const td = hDist[p]; hDist[p] = hDist[idx]; hDist[idx] = td;
                    const tn = hNode[p]; hNode[p] = hNode[idx]; hNode[idx] = tn;
                    idx = p;
                }
            }
            e = next[e];
        }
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
