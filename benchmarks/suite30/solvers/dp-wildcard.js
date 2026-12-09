// Wildcard Matching DP ('*' matches any sequence, '?' matches any single char)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const s = lines[0].trim();
    const p = lines[1].trim();
    const sc = [];
    const pc = [];
    for (let i = 0; i < s.length; i++) sc.push(s.charCodeAt(i));
    for (let i = 0; i < p.length; i++) pc.push(p.charCodeAt(i));
    return [sc, pc];
}

function solve(data) {
    const s = data[0];
    const p = data[1];
    const n = s.length;
    const m = p.length;
    let prev = new Array(m + 1).fill(0);
    let curr = new Array(m + 1).fill(0);
    prev[0] = 1;
    for (let j = 1; j <= m; j++) {
        if (p[j - 1] === 42) prev[j] = prev[j - 1]; // '*'
    }
    for (let i = 1; i <= n; i++) {
        curr[0] = 0;
        const sc = s[i - 1];
        for (let j = 1; j <= m; j++) {
            const pc = p[j - 1];
            if (pc === 42) {
                curr[j] = (prev[j] !== 0 || curr[j - 1] !== 0) ? 1 : 0;
            } else if (pc === 63 || pc === sc) {
                curr[j] = prev[j - 1];
            } else {
                curr[j] = 0;
            }
        }
        for (let j = 0; j <= m; j++) prev[j] = curr[j];
    }
    return prev[m];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
