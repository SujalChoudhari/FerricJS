// Tarjan Strongly Connected Components (iterative/recursive)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const n = Number(lines[0].trim());
    const eu = [];
    const ev = [];
    for (let i = 1; i < lines.length; i++) {
        const p = lines[i].trim().split(" ");
        eu.push(Number(p[0]));
        ev.push(Number(p[1]));
    }
    return [n, eu, ev];
}

function tarjanDfs(u, head, next, ev, disc, low, onStack, st, state) {
    state[0]++;
    disc[u] = state[0];
    low[u] = state[0];
    st.push(u);
    onStack[u] = 1;

    let e = head[u];
    while (e !== -1) {
        const v = ev[e];
        if (disc[v] === 0) {
            tarjanDfs(v, head, next, ev, disc, low, onStack, st, state);
            if (low[v] < low[u]) low[u] = low[v];
        } else if (onStack[v] !== 0) {
            if (disc[v] < low[u]) low[u] = disc[v];
        }
        e = next[e];
    }

    if (low[u] === disc[u]) {
        let size = 0;
        while (true) {
            const w = st.pop();
            onStack[w] = 0;
            size++;
            if (w === u) break;
        }
        state[1]++;
        if (size > state[2]) state[2] = size;
    }
}

function solve(data) {
    const n = data[0];
    const eu = data[1];
    const ev = data[2];
    const m = eu.length;
    const head = new Array(n).fill(-1);
    const next = new Array(m).fill(-1);
    for (let i = 0; i < m; i++) {
        const u = eu[i];
        next[i] = head[u];
        head[u] = i;
    }

    const disc = new Array(n).fill(0);
    const low = new Array(n).fill(0);
    const onStack = new Array(n).fill(0);
    const st = [];
    const state = [0, 0, 0]; // [timer, sccCount, maxSccSize]

    for (let i = 0; i < n; i++) {
        if (disc[i] === 0) {
            tarjanDfs(i, head, next, ev, disc, low, onStack, st, state);
        }
    }
    return state[1] * 100000 + state[2];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
