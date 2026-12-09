// 0/1 Knapsack (1D rolling DP)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const cap = Number(lines[0].trim());
    const weights = [];
    const values = [];
    for (let i = 1; i < lines.length; i++) {
        const p = lines[i].trim().split(" ");
        weights.push(Number(p[0]));
        values.push(Number(p[1]));
    }
    return [cap, weights, values];
}

function solve(data) {
    const cap = data[0];
    const weights = data[1];
    const values = data[2];
    const dp = new Array(cap + 1).fill(0);
    for (let i = 0; i < weights.length; i++) {
        const w = weights[i];
        const v = values[i];
        for (let c = cap; c >= w; c--) {
            const cand = dp[c - w] + v;
            if (cand > dp[c]) dp[c] = cand;
        }
    }
    return dp[cap];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
