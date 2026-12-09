// Advent of Code 2020 Day 20, Part 2: Jurassic Jigsaw
function parseInput(raw) {
    const blocks = raw.trim().split("\n\n");
    const tiles = [];
    for (let i = 0; i < blocks.length; i++) {
        const lines = blocks[i].trim().split("\n");
        const header = lines[0].trim();
        const id = Number(header.slice(5, header.length - 1));
        const grid = [];
        for (let r = 1; r < lines.length; r++) {
            const row = [];
            const s = lines[r].trim();
            for (let c = 0; c < s.length; c++) {
                row.push(s.charCodeAt(c) === 35 ? 1 : 0);
            }
            grid.push(row);
        }
        tiles.push([id, grid]);
    }
    return tiles;
}

function orientGrid(g, ori) {
    const n = g.length;
    const rot = ori & 3;
    const flip = (ori >> 2) & 1;
    const out = [];
    for (let r = 0; r < n; r++) {
        const row = [];
        for (let c = 0; c < n; c++) {
            let sr = r;
            let sc = c;
            if (flip === 1) sc = n - 1 - sc;
            for (let k = 0; k < rot; k++) {
                const tr = sc;
                const tc = n - 1 - sr;
                sr = tr;
                sc = tc;
            }
            row.push(g[sr][sc]);
        }
        out.push(row);
    }
    return out;
}

function edgeCode(g, side) {
    const n = g.length;
    let code = 0;
    for (let i = 0; i < n; i++) {
        let bit = 0;
        if (side === 0) bit = g[0][i];           // top
        else if (side === 1) bit = g[i][n - 1];  // right
        else if (side === 2) bit = g[n - 1][i];  // bottom
        else bit = g[i][0];                      // left
        code = (code << 1) | bit;
    }
    return code;
}

function backtrackJigsaw(pos, count, side, allEdges, placedTile, placedOri, used) {
    if (pos === count) return true;
    const r = Math.floor(pos / side);
    const c = pos % side;
    const needTop = r > 0 ? allEdges[placedTile[pos - side]][placedOri[pos - side]][2] : -1;
    const needLeft = c > 0 ? allEdges[placedTile[pos - 1]][placedOri[pos - 1]][1] : -1;

    for (let t = 0; t < count; t++) {
        if (used[t] !== 0) continue;
        for (let o = 0; o < 8; o++) {
            const e = allEdges[t][o];
            if (needTop !== -1 && e[0] !== needTop) continue;
            if (needLeft !== -1 && e[3] !== needLeft) continue;
            used[t] = 1;
            placedTile[pos] = t;
            placedOri[pos] = o;
            if (backtrackJigsaw(pos + 1, count, side, allEdges, placedTile, placedOri, used)) return true;
            used[t] = 0;
        }
    }
    return false;
}

function solve(tiles) {
    const count = tiles.length;
    const side = Math.round(Math.sqrt(count));
    const tileN = tiles[0][1].length;

    // Precompute all 8 orientations and their 4 edge codes [top, right, bottom, left]
    const allOris = [];
    const allEdges = [];
    for (let t = 0; t < count; t++) {
        const oris = [];
        const edges = [];
        for (let o = 0; o < 8; o++) {
            const og = orientGrid(tiles[t][1], o);
            oris.push(og);
            edges.push([edgeCode(og, 0), edgeCode(og, 1), edgeCode(og, 2), edgeCode(og, 3)]);
        }
        allOris.push(oris);
        allEdges.push(edges);
    }

    const placedTile = new Array(count).fill(-1);
    const placedOri = new Array(count).fill(-1);
    const used = new Array(count).fill(0);

    backtrackJigsaw(0, count, side, allEdges, placedTile, placedOri, used);

    const inner = tileN - 2;
    const imgN = side * inner;
    const img = [];
    for (let r = 0; r < imgN; r++) {
        img.push(new Array(imgN).fill(0));
    }
    for (let br = 0; br < side; br++) {
        for (let bc = 0; bc < side; bc++) {
            const pos = br * side + bc;
            const g = allOris[placedTile[pos]][placedOri[pos]];
            for (let r = 0; r < inner; r++) {
                for (let c = 0; c < inner; c++) {
                    img[br * inner + r][bc * inner + c] = g[r + 1][c + 1];
                }
            }
        }
    }

    let totalHashes = 0;
    for (let r = 0; r < imgN; r++) {
        for (let c = 0; c < imgN; c++) {
            totalHashes += img[r][c];
        }
    }

    const mR = [0, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2];
    const mC = [18, 0, 5, 6, 11, 12, 17, 18, 19, 1, 4, 7, 10, 13, 16];

    for (let o = 0; o < 8; o++) {
        const og = orientGrid(img, o);
        let monsters = 0;
        for (let r = 0; r + 2 < imgN; r++) {
            for (let c = 0; c + 19 < imgN; c++) {
                let ok = true;
                for (let k = 0; k < 15; k++) {
                    if (og[r + mR[k]][c + mC[k]] !== 1) {
                        ok = false;
                        break;
                    }
                }
                if (ok) monsters++;
            }
        }
        if (monsters > 0) {
            return totalHashes - monsters * 15;
        }
    }
    return totalHashes;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
