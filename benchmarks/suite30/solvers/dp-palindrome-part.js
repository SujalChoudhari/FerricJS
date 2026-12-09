// Minimum Palindrome Partitioning Cuts (O(N^2) DP)
function parseInput(raw) {
    const s = raw.trim();
    const codes = [];
    for (let i = 0; i < s.length; i++) codes.push(s.charCodeAt(i));
    return codes;
}

function solve(codes) {
    const n = codes.length;
    const cuts = new Array(n).fill(0);
    for (let i = 0; i < n; i++) cuts[i] = i;

    for (let center = 0; center < n; center++) {
        // Odd length palindromes
        let l = center;
        let r = center;
        while (l >= 0 && r < n && codes[l] === codes[r]) {
            const cand = l === 0 ? 0 : cuts[l - 1] + 1;
            if (cand < cuts[r]) cuts[r] = cand;
            l--;
            r++;
        }
        // Even length palindromes
        l = center;
        r = center + 1;
        while (l >= 0 && r < n && codes[l] === codes[r]) {
            const cand = l === 0 ? 0 : cuts[l - 1] + 1;
            if (cand < cuts[r]) cuts[r] = cand;
            l--;
            r++;
        }
    }
    return cuts[n - 1];
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
