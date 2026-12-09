// Z-Algorithm Prefix Function (sum of Z array)
function parseInput(raw) {
    const s = raw.trim();
    const codes = [];
    for (let i = 0; i < s.length; i++) codes.push(s.charCodeAt(i));
    return codes;
}

function solve(s) {
    const n = s.length;
    const z = new Array(n).fill(0);
    let l = 0;
    let r = 0;
    let sum = 0;
    for (let i = 1; i < n; i++) {
        let zi = 0;
        if (i < r) {
            const rem = r - i;
            zi = z[i - l] < rem ? z[i - l] : rem;
        }
        while (i + zi < n && s[zi] === s[i + zi]) zi++;
        z[i] = zi;
        if (i + zi > r) {
            l = i;
            r = i + zi;
        }
        sum += zi;
    }
    return sum;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
