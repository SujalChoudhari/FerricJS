// Super Egg Drop (O(K * M) moves DP)
function parseInput(raw) {
    const parts = raw.trim().split(" ");
    return [Number(parts[0]), Number(parts[1])];
}

function solve(data) {
    const k = data[0];
    const n = data[1];
    const dp = new Array(k + 1).fill(0);
    let moves = 0;
    while (dp[k] < n) {
        moves++;
        for (let e = k; e >= 1; e--) {
            dp[e] = dp[e] + dp[e - 1] + 1;
        }
    }
    return moves;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
