// Sieve of Eratosthenes (count primes up to N)
function parseInput(raw) {
    return Number(raw.trim());
}

function solve(n) {
    if (n < 2) return 0;
    const isComp = new Array(n + 1).fill(0);
    let count = 0;
    for (let i = 2; i * i <= n; i++) {
        if (isComp[i] === 0) {
            for (let j = i * i; j <= n; j += i) {
                isComp[j] = 1;
            }
        }
    }
    for (let i = 2; i <= n; i++) {
        if (isComp[i] === 0) count++;
    }
    return count;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
