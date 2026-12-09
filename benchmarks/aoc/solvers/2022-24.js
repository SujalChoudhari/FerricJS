// Advent of Code 2022 Day 24, Part 2: Blizzard Basin
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const rows = lines.length;
    const cols = lines[0].trim().length;
    const grid = [];
    for (let r = 0; r < rows; r++) {
        const s = lines[r].trim();
        const row = [];
        for (let c = 0; c < cols; c++) {
            row.push(s.charCodeAt(c));
        }
        grid.push(row);
    }
    return grid;
}

function gcd(a, b) {
    while (b !== 0) {
        const t = a % b;
        a = b;
        b = t;
    }
    return a;
}

function isFree(grid, rows, cols, innerR, innerC, r, c, t) {
    if (r < 0 || r >= rows || c < 0 || c >= cols) return false;
    if (grid[r][c] === 35) return false;
    if (r === 0 || r === rows - 1) return true;
    const ir = r - 1;
    const ic = c - 1;
    const upR = (ir + (t % innerR)) % innerR + 1;
    const dnR = (ir - (t % innerR) + innerR) % innerR + 1;
    const ltC = (ic + (t % innerC)) % innerC + 1;
    const rtC = (ic - (t % innerC) + innerC) % innerC + 1;
    if (grid[upR][c] === 94) return false;  // '^'
    if (grid[dnR][c] === 118) return false; // 'v'
    if (grid[r][ltC] === 60) return false;  // '<'
    if (grid[r][rtC] === 62) return false;  // '>'
    return true;
}

function bfsBlizzard(grid, rows, cols, innerR, innerC, period, sr, sc, tr, tc, startT) {
    const dr = [0, 1, -1, 0, 0];
    const dc = [0, 0, 0, 1, -1];
    let frontier = [sr * cols + sc];
    let t = startT;
    const seen = new Array(rows * cols).fill(-1);

    while (frontier.length > 0) {
        const nt = t + 1;
        const nextFrontier = [];
        for (let i = 0; i < frontier.length; i++) {
            const pos = frontier[i];
            const r = Math.floor(pos / cols);
            const c = pos % cols;
            for (let k = 0; k < 5; k++) {
                const nr = r + dr[k];
                const nc = c + dc[k];
                if (nr === tr && nc === tc) return nt;
                if (!isFree(grid, rows, cols, innerR, innerC, nr, nc, nt)) continue;
                const nPos = nr * cols + nc;
                if (seen[nPos] !== nt) {
                    seen[nPos] = nt;
                    nextFrontier.push(nPos);
                }
            }
        }
        frontier = nextFrontier;
        t = nt;
        if (t - startT > period * 4 + 1000) return -1;
    }
    return -1;
}

function solve(grid) {
    const rows = grid.length;
    const cols = grid[0].length;
    const innerR = rows - 2;
    const innerC = cols - 2;
    const period = (innerR * innerC) / gcd(innerR, innerC);

    let startC = 1;
    let goalC = cols - 2;
    for (let c = 0; c < cols; c++) {
        if (grid[0][c] === 46) startC = c;
        if (grid[rows - 1][c] === 46) goalC = c;
    }

    const t1 = bfsBlizzard(grid, rows, cols, innerR, innerC, period, 0, startC, rows - 1, goalC, 0);
    const t2 = bfsBlizzard(grid, rows, cols, innerR, innerC, period, rows - 1, goalC, 0, startC, t1);
    return bfsBlizzard(grid, rows, cols, innerR, innerC, period, 0, startC, rows - 1, goalC, t2);
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
