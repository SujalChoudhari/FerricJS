// Longest Common Subsequence (rolling 1D DP)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const a = [];
    const b = [];
    const sa = lines[0].trim();
    const sb = lines[1].trim();
    for (let i = 0; i < sa.length; i++) a.push(sa.charCodeAt(i));
    for (let i = 0; i < sb.length; i++) b.push(sb.charCodeAt(i));
    return [a, b];
}

function solve(data) {
    const a = data[0];
    const b = data[1];
    const n = a.length;
    const m = b.length;
    let prev = new Array(m + 1).fill(0);
    let curr = new Array(m + 1).fill(0);
    for (let i = 1; i <= n; i++) {
        const ai = a[i - 1];
        for (let j = 1; j <= m; j++) {
            if (ai === b[j - 1]) {
                curr[j] = prev[j - 1] + 1;
            } else {
                const up = prev[j];
                const left = curr[j - 1];
                curr[j] = up > left ? up : left;
            }
        }
        for (let j = 0; j <= m; j++) {
            prev[j] = curr[j];
            curr[j] = 0;
        }
    }
    return prev[m];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
