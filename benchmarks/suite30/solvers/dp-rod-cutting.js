// Rod Cutting (Unbounded Knapsack DP)
function parseInput(raw) {
    const parts = raw.trim().split(" ");
    const prices = [];
    for (let i = 0; i < parts.length; i++) prices.push(Number(parts[i]));
    return prices;
}

function solve(prices) {
    const n = prices.length;
    const dp = new Array(n + 1).fill(0);
    for (let i = 1; i <= n; i++) {
        let best = 0;
        for (let j = 1; j <= i; j++) {
            const cand = prices[j - 1] + dp[i - j];
            if (cand > best) best = cand;
        }
        dp[i] = best;
    }
    return dp[n];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
