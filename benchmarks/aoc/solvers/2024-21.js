// Advent of Code 2024 Day 21, Part 2: Keypad Conundrum
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const codes = [];
    for (let i = 0; i < lines.length; i++) {
        codes.push(lines[i].trim());
    }
    return codes;
}

// Numeric keypad positions (char -> r*3 + c, gap at (3,0)):
// 7 8 9
// 4 5 6
// 1 2 3
// . 0 A
function numPos(ch) {
    if (ch === 55) return 0; // '7'
    if (ch === 56) return 1; // '8'
    if (ch === 57) return 2; // '9'
    if (ch === 52) return 3; // '4'
    if (ch === 53) return 4; // '5'
    if (ch === 54) return 5; // '6'
    if (ch === 49) return 6; // '1'
    if (ch === 50) return 7; // '2'
    if (ch === 51) return 8; // '3'
    if (ch === 48) return 10; // '0'
    return 11; // 'A'
}

// Directional keypad: 0:^, 1:A, 2:<, 3:v, 4:> (gap at (0,0) -> index -1)
// . ^ A
// < v >
function dirCoord(id) {
    if (id === 0) return [0, 1];
    if (id === 1) return [0, 2];
    if (id === 2) return [1, 0];
    if (id === 3) return [1, 1];
    return [1, 2];
}

function dirSeqCost(seq, depth, memo) {
    if (depth === 0) return seq.length;
    let total = 0;
    let prev = 1; // 'A'
    for (let i = 0; i < seq.length; i++) {
        const cur = seq[i];
        total += stepCost(prev, cur, depth, memo);
        prev = cur;
    }
    return total;
}

function stepCost(fromId, toId, depth, memo) {
    if (fromId === toId) return 1;
    const key = fromId + "," + toId + "," + depth;
    if (memo[key] !== undefined) return memo[key];

    const fc = dirCoord(fromId);
    const tc = dirCoord(toId);
    const dr = tc[0] - fc[0];
    const dc = tc[1] - fc[1];
    const vMove = dr > 0 ? 3 : 0; // v or ^
    const hMove = dc > 0 ? 4 : 2; // > or <
    const vCount = Math.abs(dr);
    const hCount = Math.abs(dc);

    let best = Infinity;

    // Horizontal first (avoiding gap at (0,0))
    if (!(fc[0] === 0 && tc[1] === 0)) {
        const seq = [];
        for (let i = 0; i < hCount; i++) seq.push(hMove);
        for (let i = 0; i < vCount; i++) seq.push(vMove);
        seq.push(1);
        const c = dirSeqCost(seq, depth - 1, memo);
        if (c < best) best = c;
    }

    // Vertical first (avoiding gap at (0,0))
    if (!(tc[0] === 0 && fc[1] === 0)) {
        const seq = [];
        for (let i = 0; i < vCount; i++) seq.push(vMove);
        for (let i = 0; i < hCount; i++) seq.push(hMove);
        seq.push(1);
        const c = dirSeqCost(seq, depth - 1, memo);
        if (c < best) best = c;
    }

    memo[key] = best;
    return best;
}

function numCodeCost(code, dirDepth, memo) {
    let total = 0;
    let prevPos = 11; // 'A'
    for (let i = 0; i < code.length; i++) {
        const curPos = numPos(code.charCodeAt(i));
        const fr = Math.floor(prevPos / 3);
        const fc = prevPos % 3;
        const tr = Math.floor(curPos / 3);
        const tc = curPos % 3;
        const dr = tr - fr;
        const dc = tc - fc;
        const vMove = dr > 0 ? 3 : 0;
        const hMove = dc > 0 ? 4 : 2;
        const vCount = Math.abs(dr);
        const hCount = Math.abs(dc);

        let best = Infinity;
        // Horizontal first (avoiding gap at (3,0))
        if (!(fr === 3 && tc === 0)) {
            const seq = [];
            for (let k = 0; k < hCount; k++) seq.push(hMove);
            for (let k = 0; k < vCount; k++) seq.push(vMove);
            seq.push(1);
            const c = dirSeqCost(seq, dirDepth, memo);
            if (c < best) best = c;
        }
        // Vertical first (avoiding gap at (3,0))
        if (!(tr === 3 && fc === 0)) {
            const seq = [];
            for (let k = 0; k < vCount; k++) seq.push(vMove);
            for (let k = 0; k < hCount; k++) seq.push(hMove);
            seq.push(1);
            const c = dirSeqCost(seq, dirDepth, memo);
            if (c < best) best = c;
        }
        total += best;
        prevPos = curPos;
    }
    return total;
}

function solve(codes) {
    const memo = {};
    let total = 0;
    for (let i = 0; i < codes.length; i++) {
        const code = codes[i];
        const numVal = parseInt(code.slice(0, code.length - 1), 10);
        total += numVal * numCodeCost(code, 25, memo);
    }
    return total;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
