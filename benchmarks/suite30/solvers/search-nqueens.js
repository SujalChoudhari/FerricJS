// N-Queens Bitmask Backtracking (exact solution count)
function parseInput(raw) {
    return Number(raw.trim());
}

function countQueens(allMask, cols, d1, d2) {
    if (cols === allMask) return 1;
    let avail = allMask & ~(cols | d1 | d2);
    let total = 0;
    while (avail !== 0) {
        const bit = avail & -avail;
        avail ^= bit;
        total += countQueens(allMask, cols | bit, (d1 | bit) << 1, (d2 | bit) >> 1);
    }
    return total;
}

function solve(n) {
    const allMask = (1 << n) - 1;
    return countQueens(allMask, 0, 0, 0);
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
