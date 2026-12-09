// Floyd-Warshall All-Pairs Shortest Paths (flat N*N array)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const n = lines.length;
    const flat = [];
    for (let i = 0; i < n; i++) {
        const parts = lines[i].trim().split(" ");
        for (let j = 0; j < n; j++) flat.push(Number(parts[j]));
    }
    return [n, flat];
}

function solve(data) {
    const n = data[0];
    const src = data[1];
    const dist = new Array(n * n).fill(0);
    for (let i = 0; i < n * n; i++) dist[i] = src[i];

    for (let k = 0; k < n; k++) {
        const kn = k * n;
        for (let i = 0; i < n; i++) {
            const inOff = i * n;
            const dik = dist[inOff + k];
            for (let j = 0; j < n; j++) {
                const cand = dik + dist[kn + j];
                if (cand < dist[inOff + j]) dist[inOff + j] = cand;
            }
        }
    }

    let sum = 0;
    for (let i = 0; i < n * n; i++) sum += dist[i];
    return sum;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
