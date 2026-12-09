// Advent of Code 2023 Day 25, Part 1: Snowverload
function getNodeId(name, nameToId, adj) {
    if (nameToId[name] === undefined) {
        nameToId[name] = adj.length;
        adj.push([]);
    }
    return nameToId[name];
}

function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const nameToId = {};
    const adj = [];

    for (let i = 0; i < lines.length; i++) {
        const parts = lines[i].trim().split(": ");
        const u = getNodeId(parts[0], nameToId, adj);
        const neighbors = parts[1].trim().split(" ");
        for (let j = 0; j < neighbors.length; j++) {
            const v = getNodeId(neighbors[j], nameToId, adj);
            adj[u].push(v);
            adj[v].push(u);
        }
    }
    return adj;
}

function addDirEdge(u, v, edgeTo, edgeNext, headEdge) {
    const idx = edgeTo.length;
    edgeTo.push(v);
    edgeNext.push(headEdge[u]);
    headEdge[u] = idx;
    return idx;
}

function solve(adj) {
    const n = adj.length;
    const edgeTo = [];
    const edgeRev = [];
    const headEdge = new Array(n).fill(-1);
    const edgeNext = [];

    for (let u = 0; u < n; u++) {
        const nb = adj[u];
        for (let j = 0; j < nb.length; j++) {
            const v = nb[j];
            if (u < v) {
                const e1 = addDirEdge(u, v, edgeTo, edgeNext, headEdge);
                const e2 = addDirEdge(v, u, edgeTo, edgeNext, headEdge);
                edgeRev.push(e2);
                edgeRev.push(e1);
            }
        }
    }

    const totalEdges = edgeTo.length;
    const cap = new Array(totalEdges).fill(1);
    const parentNode = new Array(n).fill(-1);
    const parentEdge = new Array(n).fill(-1);
    const visited = new Array(n).fill(0);
    let stamp = 0;

    // Fix source = 0, test each target t = 1..n-1 with max-flow capped at 4
    for (let t = 1; t < n; t++) {
        for (let i = 0; i < totalEdges; i++) cap[i] = 1;
        let flow = 0;

        while (flow < 4) {
            stamp++;
            const q = [0];
            visited[0] = stamp;
            let qh = 0;
            let found = false;

            while (qh < q.length && !found) {
                const u = q[qh++];
                let e = headEdge[u];
                while (e !== -1) {
                    if (cap[e] > 0) {
                        const v = edgeTo[e];
                        if (visited[v] !== stamp) {
                            visited[v] = stamp;
                            parentNode[v] = u;
                            parentEdge[v] = e;
                            if (v === t) {
                                found = true;
                                break;
                            }
                            q.push(v);
                        }
                    }
                    e = edgeNext[e];
                }
            }
            if (!found) break;

            flow++;
            let cur = t;
            while (cur !== 0) {
                const e = parentEdge[cur];
                cap[e] -= 1;
                cap[edgeRev[e]] += 1;
                cur = parentNode[cur];
            }
        }

        if (flow === 3) {
            // Reachable from 0 in residual graph gives one side of the min-cut
            stamp++;
            const q = [0];
            visited[0] = stamp;
            let qh = 0;
            while (qh < q.length) {
                const u = q[qh++];
                let e = headEdge[u];
                while (e !== -1) {
                    if (cap[e] > 0) {
                        const v = edgeTo[e];
                        if (visited[v] !== stamp) {
                            visited[v] = stamp;
                            q.push(v);
                        }
                    }
                    e = edgeNext[e];
                }
            }
            const sideA = q.length;
            return sideA * (n - sideA);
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
