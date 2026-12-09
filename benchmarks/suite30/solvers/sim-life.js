// Conway's Game of Life (flat 2D grid simulation)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const first = lines[0].trim().split(" ");
    const rows = Number(first[0]);
    const cols = Number(first[1]);
    const gens = Number(first[2]);
    const grid = [];
    for (let r = 0; r < rows; r++) {
        const s = lines[r + 1].trim();
        for (let c = 0; c < cols; c++) {
            grid.push(s.charCodeAt(c) === 35 ? 1 : 0);
        }
    }
    return [rows, cols, gens, grid];
}

function solve(data) {
    const rows = data[0];
    const cols = data[1];
    const gens = data[2];
    const src = data[3];
    const size = rows * cols;
    const a = new Array(size).fill(0);
    const b = new Array(size).fill(0);
    for (let i = 0; i < size; i++) a[i] = src[i];

    for (let g = 0; g < gens; g++) {
        const cur = (g & 1) === 0 ? a : b;
        const nxt = (g & 1) === 0 ? b : a;
        for (let r = 0; r < rows; r++) {
            const rm1 = r > 0 ? (r - 1) * cols : -1;
            const r0 = r * cols;
            const rp1 = r + 1 < rows ? (r + 1) * cols : -1;
            for (let c = 0; c < cols; c++) {
                let nb = 0;
                if (rm1 >= 0) {
                    if (c > 0) nb += cur[rm1 + c - 1];
                    nb += cur[rm1 + c];
                    if (c + 1 < cols) nb += cur[rm1 + c + 1];
                }
                if (c > 0) nb += cur[r0 + c - 1];
                if (c + 1 < cols) nb += cur[r0 + c + 1];
                if (rp1 >= 0) {
                    if (c > 0) nb += cur[rp1 + c - 1];
                    nb += cur[rp1 + c];
                    if (c + 1 < cols) nb += cur[rp1 + c + 1];
                }
                const alive = cur[r0 + c];
                nxt[r0 + c] = (nb === 3 || (alive === 1 && nb === 2)) ? 1 : 0;
            }
        }
    }

    const finalGrid = (gens & 1) === 0 ? a : b;
    let aliveCount = 0;
    for (let i = 0; i < size; i++) aliveCount += finalGrid[i];
    return aliveCount;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
