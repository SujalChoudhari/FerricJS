// Advent of Code 2023 Day 12, Part 2: Hot Springs
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const rows = [];
    for (let i = 0; i < lines.length; i++) {
        const parts = lines[i].trim().split(" ");
        const pat = parts[0];
        const numsStr = parts[1].split(",");
        const nums = [];
        for (let j = 0; j < numsStr.length; j++) {
            nums.push(Number(numsStr[j]));
        }
        // Part 2: unfold 5x
        let fullPat = pat;
        const fullNums = [];
        for (let k = 0; k < 5; k++) {
            if (k > 0) fullPat += "?" + pat;
            for (let j = 0; j < nums.length; j++) {
                fullNums.push(nums[j]);
            }
        }
        rows.push([fullPat, fullNums]);
    }
    return rows;
}

function dpSprings(i, g, n, m, gLen, codes, groups, memo) {
    if (g === m) {
        for (let k = i; k < n; k++) {
            if (codes[k] === 35) return 0;
        }
        return 1;
    }
    if (i >= n) return 0;
    const key = i * gLen + g;
    if (memo[key] !== -1) return memo[key];

    let res = 0;
    const ch = codes[i];
    if (ch === 46 || ch === 63) {
        res += dpSprings(i + 1, g, n, m, gLen, codes, groups, memo);
    }
    if (ch === 35 || ch === 63) {
        const need = groups[g];
        if (i + need <= n) {
            let ok = true;
            for (let k = 0; k < need; k++) {
                if (codes[i + k] === 46) {
                    ok = false;
                    break;
                }
            }
            if (ok && codes[i + need] !== 35) {
                res += dpSprings(i + need + 1, g + 1, n, m, gLen, codes, groups, memo);
            }
        }
    }
    memo[key] = res;
    return res;
}

function countRow(pat, groups) {
    const n = pat.length;
    const m = groups.length;
    const codes = [];
    for (let i = 0; i < n; i++) {
        codes.push(pat.charCodeAt(i)); // '.'=46, '#'=35, '?'=63
    }

    codes.push(46);
    const pLen = n + 1;
    const gLen = m + 1;
    const memo = new Array(pLen * gLen).fill(-1);

    return dpSprings(0, 0, n, m, gLen, codes, groups, memo);
}

function solve(rows) {
    let total = 0;
    for (let i = 0; i < rows.length; i++) {
        total += countRow(rows[i][0], rows[i][1]);
    }
    return total;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
