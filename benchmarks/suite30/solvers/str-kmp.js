// KMP Pattern Matching (count matches)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const t = lines[0].trim();
    const p = lines[1].trim();
    const tc = [];
    const pc = [];
    for (let i = 0; i < t.length; i++) tc.push(t.charCodeAt(i));
    for (let i = 0; i < p.length; i++) pc.push(p.charCodeAt(i));
    return [tc, pc];
}

function solve(data) {
    const text = data[0];
    const pat = data[1];
    const n = text.length;
    const m = pat.length;
    const lps = new Array(m).fill(0);
    let len = 0;
    for (let i = 1; i < m; i++) {
        while (len > 0 && pat[i] !== pat[len]) len = lps[len - 1];
        if (pat[i] === pat[len]) len++;
        lps[i] = len;
    }

    let count = 0;
    let j = 0;
    for (let i = 0; i < n; i++) {
        while (j > 0 && text[i] !== pat[j]) j = lps[j - 1];
        if (text[i] === pat[j]) j++;
        if (j === m) {
            count++;
            j = lps[j - 1];
        }
    }
    return count;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
