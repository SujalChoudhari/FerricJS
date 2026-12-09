// Subset Sum Count (DP mod 1e9+7)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const target = Number(lines[0].trim());
    const parts = lines[1].trim().split(" ");
    const nums = [];
    for (let i = 0; i < parts.length; i++) nums.push(Number(parts[i]));
    return [target, nums];
}

function solve(data) {
    const target = data[0];
    const nums = data[1];
    const dp = new Array(target + 1).fill(0);
    dp[0] = 1;
    const MOD = 1000000007;
    for (let i = 0; i < nums.length; i++) {
        const x = nums[i];
        for (let s = target; s >= x; s--) {
            dp[s] = (dp[s] + dp[s - x]) % MOD;
        }
    }
    return dp[target];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
