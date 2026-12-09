// Levenshtein Edit Distance (rolling 1D DP)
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
    const prev = new Array(m + 1).fill(0);
    const curr = new Array(m + 1).fill(0);
    for (let j = 0; j <= m; j++) prev[j] = j;

    for (let i = 1; i <= n; i++) {
        curr[0] = i;
        const ai = a[i - 1];
        for (let j = 1; j <= m; j++) {
            if (ai === b[j - 1]) {
                curr[j] = prev[j - 1];
            } else {
                let best = prev[j];
                if (curr[j - 1] < best) best = curr[j - 1];
                if (prev[j - 1] < best) best = prev[j - 1];
                curr[j] = best + 1;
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
