// Matrix Exponentiation mod 1e9+7 (K x K matrix ^ P)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const first = lines[0].trim().split(" ");
    const k = Number(first[0]);
    const p = Number(first[1]);
    const mat = [];
    for (let i = 1; i <= k; i++) {
        const parts = lines[i].trim().split(" ");
        for (let j = 0; j < k; j++) mat.push(Number(parts[j]));
    }
    return [k, p, mat];
}

function matMul(a, b, c, k, mod) {
    for (let i = 0; i < k; i++) {
        const ik = i * k;
        for (let j = 0; j < k; j++) {
            let sum = 0;
            for (let t = 0; t < k; t++) {
                sum = (sum + a[ik + t] * b[t * k + j]) % mod;
            }
            c[ik + j] = sum;
        }
    }
}

function solve(data) {
    const k = data[0];
    let p = data[1];
    const baseSrc = data[2];
    const MOD = 1000000007;

    const base = new Array(k * k).fill(0);
    const res = new Array(k * k).fill(0);
    const tmp = new Array(k * k).fill(0);
    for (let i = 0; i < k * k; i++) base[i] = baseSrc[i] % MOD;
    for (let i = 0; i < k; i++) res[i * k + i] = 1;

    while (p > 0) {
        if ((p % 2) === 1) {
            matMul(res, base, tmp, k, MOD);
            for (let i = 0; i < k * k; i++) res[i] = tmp[i];
        }
        p = Math.floor(p / 2);
        if (p > 0) {
            matMul(base, base, tmp, k, MOD);
            for (let i = 0; i < k * k; i++) base[i] = tmp[i];
        }
    }

    let trace = 0;
    for (let i = 0; i < k; i++) trace = (trace + res[i * k + i]) % MOD;
    return trace;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
