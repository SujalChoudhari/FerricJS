// O(n³) interval DP, O(n²) space.
function maxCoins(nums) {
    const balloons = [1];
    let k = 0;
    while (k < nums.length) {
        balloons.push(nums[k]);
        k = k + 1;
    }
    balloons.push(1);

    const dp = [];
    let i = 0;
    while (i < balloons.length) {
        const row = [];
        let j = 0;
        while (j < balloons.length) {
            row.push(0);
            j = j + 1;
        }
        dp.push(row);
        i = i + 1;
    }

    let width = 2;
    while (width < balloons.length) {
        let left = 0;
        while (left + width < balloons.length) {
            const right = left + width;
            let last = left + 1;
            while (last < right) {
                const score = dp[left][last] + dp[last][right]
                    + balloons[left] * balloons[last] * balloons[right];
                if (score > dp[left][right]) dp[left][right] = score;
                last = last + 1;
            }
            left = left + 1;
        }
        width = width + 1;
    }
    return dp[0][balloons.length - 1];
}
