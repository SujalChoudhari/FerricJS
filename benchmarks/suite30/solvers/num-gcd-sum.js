// Euler Totient & Pairwise GCD Sum (Phi sieve + prefix sum)
function parseInput(raw) {
    return Number(raw.trim());
}

function solve(n) {
    const phi = new Array(n + 1).fill(0);
    for (let i = 0; i <= n; i++) phi[i] = i;
    for (let i = 2; i <= n; i++) {
        if (phi[i] === i) {
            for (let j = i; j <= n; j += i) {
                phi[j] -= phi[j] / i;
            }
        }
    }
    let total = 0;
    for (let d = 1; d <= n; d++) {
        const m = Math.floor(n / d);
        let sumPhi = 0;
        for (let k = 2; k <= m; k++) sumPhi += phi[k];
        total += d * sumPhi;
    }
    return total;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
