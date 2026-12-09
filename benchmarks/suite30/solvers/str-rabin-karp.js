// Rabin-Karp Rolling Hash Substring Count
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
    const t = data[0];
    const p = data[1];
    const n = t.length;
    const m = p.length;
    if (m > n) return 0;

    const MOD = 1000000007;
    const BASE = 131;
    let pow = 1;
    let ph = 0;
    let th = 0;
    for (let i = 0; i < m; i++) {
        ph = (ph * BASE + p[i]) % MOD;
        th = (th * BASE + t[i]) % MOD;
        if (i > 0) pow = (pow * BASE) % MOD;
    }

    let count = 0;
    for (let i = 0; i <= n - m; i++) {
        if (th === ph) {
            let eq = true;
            for (let k = 0; k < m; k++) {
                if (t[i + k] !== p[k]) { eq = false; break; }
            }
            if (eq) count++;
        }
        if (i < n - m) {
            let next = th - (t[i] * pow) % MOD;
            if (next < 0) next += MOD;
            th = (next * BASE + t[i + m]) % MOD;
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
