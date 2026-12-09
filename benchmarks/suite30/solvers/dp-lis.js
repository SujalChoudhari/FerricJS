// Longest Increasing Subsequence (O(N log N) patience sorting)
function parseInput(raw) {
    const parts = raw.trim().split(" ");
    const arr = [];
    for (let i = 0; i < parts.length; i++) {
        arr.push(Number(parts[i]));
    }
    return arr;
}

function solve(arr) {
    const tails = [];
    for (let i = 0; i < arr.length; i++) {
        const x = arr[i];
        let lo = 0;
        let hi = tails.length;
        while (lo < hi) {
            const mid = (lo + hi) >> 1;
            if (tails[mid] < x) lo = mid + 1;
            else hi = mid;
        }
        if (lo === tails.length) tails.push(x);
        else tails[lo] = x;
    }
    return tails.length;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
