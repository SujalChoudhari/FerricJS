// 9x9 Sudoku Backtracking Solver (batch)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const boards = [];
    for (let i = 0; i < lines.length; i++) {
        const s = lines[i].trim();
        const b = [];
        for (let j = 0; j < 81; j++) {
            const c = s.charCodeAt(j);
            b.push(c >= 49 && c <= 57 ? c - 48 : 0);
        }
        boards.push(b);
    }
    return boards;
}

function sudokuSolve(board, rowMask, colMask, boxMask, empties, idx) {
    if (idx === empties.length) return true;
    // MRV: pick empty cell with fewest candidates
    let bestPos = idx;
    let bestCount = 10;
    let bestAvail = 0;
    for (let i = idx; i < empties.length; i++) {
        const cell = empties[i];
        const r = Math.floor(cell / 9);
        const c = cell % 9;
        const bx = Math.floor(r / 3) * 3 + Math.floor(c / 3);
        const used = rowMask[r] | colMask[c] | boxMask[bx];
        const avail = (~used) & 0x3FE;
        if (avail === 0) return false;
        // Count set bits
        let cnt = 0;
        let t = avail;
        while (t !== 0) { t &= t - 1; cnt++; }
        if (cnt < bestCount) {
            bestCount = cnt;
            bestPos = i;
            bestAvail = avail;
            if (cnt === 1) break;
        }
    }

    const cell = empties[bestPos];
    empties[bestPos] = empties[idx];
    empties[idx] = cell;

    const r = Math.floor(cell / 9);
    const c = cell % 9;
    const bx = Math.floor(r / 3) * 3 + Math.floor(c / 3);
    let avail = bestAvail;
    while (avail !== 0) {
        const bit = avail & -avail;
        avail ^= bit;
        // find digit d where (1<<d) == bit
        let d = 1;
        while ((1 << d) !== bit) d++;
        board[cell] = d;
        rowMask[r] |= bit;
        colMask[c] |= bit;
        boxMask[bx] |= bit;
        if (sudokuSolve(board, rowMask, colMask, boxMask, empties, idx + 1)) return true;
        rowMask[r] ^= bit;
        colMask[c] ^= bit;
        boxMask[bx] ^= bit;
        board[cell] = 0;
    }

    empties[idx] = empties[bestPos];
    empties[bestPos] = cell;
    return false;
}

function solve(boards) {
    let checksum = 0;
    for (let b = 0; b < boards.length; b++) {
        const src = boards[b];
        const board = new Array(81).fill(0);
        const rowMask = new Array(9).fill(0);
        const colMask = new Array(9).fill(0);
        const boxMask = new Array(9).fill(0);
        const empties = [];
        for (let i = 0; i < 81; i++) {
            const v = src[i];
            board[i] = v;
            if (v === 0) {
                empties.push(i);
            } else {
                const bit = 1 << v;
                const r = Math.floor(i / 9);
                const c = i % 9;
                const bx = Math.floor(r / 3) * 3 + Math.floor(c / 3);
                rowMask[r] |= bit;
                colMask[c] |= bit;
                boxMask[bx] |= bit;
            }
        }
        sudokuSolve(board, rowMask, colMask, boxMask, empties, 0);
        checksum += board[0] * 100 + board[1] * 10 + board[2];
    }
    return checksum;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
