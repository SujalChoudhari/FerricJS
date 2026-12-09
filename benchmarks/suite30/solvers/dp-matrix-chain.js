// Matrix Chain Multiplication (O(N^3) Interval DP)
function parseInput(raw) {
    const parts = raw.trim().split(" ");
    const dims = [];
    for (let i = 0; i < parts.length; i++) dims.push(Number(parts[i]));
    return dims;
}

function solve(dims) {
    const n = dims.length - 1;
    const dp = new Array(n * n).fill(0);
    for (let len = 2; len <= n; len++) {
        for (let i = 0; i + len <= n; i++) {
            const j = i + len - 1;
            let best = Infinity;
            for (let k = i; k < j; k++) {
                const cost = dp[i * n + k] + dp[(k + 1) * n + j] + dims[i] * dims[k + 1] * dims[j + 1];
                if (cost < best) best = cost;
            }
            dp[i * n + j] = best;
        }
    }
    return dp[n - 1];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
