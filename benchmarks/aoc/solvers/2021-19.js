// Advent of Code 2021 Day 19, Part 2: Beacon Scanner
function parseInput(raw) {
    const blocks = raw.trim().split("\n\n");
    const scanners = [];
    for (let i = 0; i < blocks.length; i++) {
        const lines = blocks[i].trim().split("\n");
        const pts = [];
        for (let r = 1; r < lines.length; r++) {
            const parts = lines[r].trim().split(",");
            pts.push([Number(parts[0]), Number(parts[1]), Number(parts[2])]);
        }
        scanners.push(pts);
    }
    return scanners;
}

function rotatePoint(p, ori) {
    const x = p[0];
    const y = p[1];
    const z = p[2];
    const facing = ori >> 2;
    const roll = ori & 3;
    let rx = x;
    let ry = y;
    let rz = z;
    if (facing === 1) { rx = -x; ry = -y; rz = z; }
    else if (facing === 2) { rx = y; ry = -x; rz = z; }
    else if (facing === 3) { rx = -y; ry = x; rz = z; }
    else if (facing === 4) { rx = z; ry = y; rz = -x; }
    else if (facing === 5) { rx = -z; ry = y; rz = x; }

    for (let k = 0; k < roll; k++) {
        const ty = ry;
        ry = -rz;
        rz = ty;
    }
    return [rx, ry, rz];
}

function solve(scanners) {
    const n = scanners.length;
    const aligned = new Array(n).fill(0);
    const positions = [];
    const worldPts = [];
    for (let i = 0; i < n; i++) {
        positions.push([0, 0, 0]);
        worldPts.push([]);
    }
    aligned[0] = 1;
    worldPts[0] = scanners[0];

    const queue = [0];
    let head = 0;

    while (head < queue.length) {
        const refIdx = queue[head++];
        const refPts = worldPts[refIdx];

        for (let cand = 0; cand < n; cand++) {
            if (aligned[cand] !== 0) continue;
            const candPts = scanners[cand];
            let matched = false;

            for (let ori = 0; ori < 24 && !matched; ori++) {
                const rot = [];
                for (let i = 0; i < candPts.length; i++) {
                    rot.push(rotatePoint(candPts[i], ori));
                }
                const counts = {};
                for (let i = 0; i < refPts.length && !matched; i++) {
                    const rp = refPts[i];
                    for (let j = 0; j < rot.length; j++) {
                        const cp = rot[j];
                        const dx = rp[0] - cp[0];
                        const dy = rp[1] - cp[1];
                        const dz = rp[2] - cp[2];
                        const key = dx + "," + dy + "," + dz;
                        const c = (counts[key] === undefined ? 0 : counts[key]) + 1;
                        counts[key] = c;
                        if (c >= 12) {
                            aligned[cand] = 1;
                            positions[cand] = [dx, dy, dz];
                            const placed = [];
                            for (let k = 0; k < rot.length; k++) {
                                placed.push([rot[k][0] + dx, rot[k][1] + dy, rot[k][2] + dz]);
                            }
                            worldPts[cand] = placed;
                            queue.push(cand);
                            matched = true;
                            break;
                        }
                    }
                }
            }
        }
    }

    let maxDist = 0;
    for (let i = 0; i < n; i++) {
        for (let j = i + 1; j < n; j++) {
            const d = Math.abs(positions[i][0] - positions[j][0])
                + Math.abs(positions[i][1] - positions[j][1])
                + Math.abs(positions[i][2] - positions[j][2]);
            if (d > maxDist) maxDist = d;
        }
    }
    return maxDist;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
