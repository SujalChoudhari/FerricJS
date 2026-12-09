// Coin Change II (number of combinations)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const amount = Number(lines[0].trim());
    const parts = lines[1].trim().split(" ");
    const coins = [];
    for (let i = 0; i < parts.length; i++) coins.push(Number(parts[i]));
    return [amount, coins];
}

function solve(data) {
    const amount = data[0];
    const coins = data[1];
    const dp = new Array(amount + 1).fill(0);
    dp[0] = 1;
    const MOD = 1000000007;
    for (let i = 0; i < coins.length; i++) {
        const c = coins[i];
        for (let a = c; a <= amount; a++) {
            dp[a] = (dp[a] + dp[a - c]) % MOD;
        }
    }
    return dp[amount];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
