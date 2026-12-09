// Modular Exponentiation Batch (using Math.imul-safe 32-bit/15-bit split or small mod)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const bases = [];
    const exps = [];
    const mods = [];
    for (let i = 0; i < lines.length; i++) {
        const p = lines[i].trim().split(" ");
        bases.push(Number(p[0]));
        exps.push(Number(p[1]));
        mods.push(Number(p[2]));
    }
    return [bases, exps, mods];
}

function modPow(base, exp, mod) {
    let res = 1;
    let b = base % mod;
    let e = exp;
    while (e > 0) {
        if ((e & 1) !== 0) res = (res * b) % mod;
        b = (b * b) % mod;
        e = Math.floor(e / 2);
    }
    return res;
}

function solve(data) {
    const bases = data[0];
    const exps = data[1];
    const mods = data[2];
    let acc = 0;
    for (let i = 0; i < bases.length; i++) {
        acc = (acc + modPow(bases[i], exps[i], mods[i])) % 1000000007;
    }
    return acc;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
