// Pure AOT demo: recursive & iterative Fibonacci with native Rust timing.
function fibRec(n) {
    if (n <= 1) return n;
    return fibRec(n - 1) + fibRec(n - 2);
}

function fibIter(n) {
    let a = 0;
    let b = 1;
    for (let i = 0; i < n; i++) {
        const next = (a + b) % 1000000007;
        a = b;
        b = next;
    }
    return a;
}

const t0 = performance.now();
const r = fibRec(35);
const t1 = performance.now();
const it = fibIter(1000000);
const t2 = performance.now();

const msRec = Math.round((t1 - t0) * 100) / 100;
const msIter = Math.round((t2 - t1) * 100) / 100;

console.log("fibRec(35)  = " + r + " in " + msRec + " ms");
console.log("fibIter(1M) = " + it + " in " + msIter + " ms");
