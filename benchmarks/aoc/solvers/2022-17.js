// Advent of Code 2022 Day 17, Part 2: Pyroclastic Flow
function parseInput(raw) {
    const s = raw.trim();
    const jets = [];
    for (let i = 0; i < s.length; i++) {
        jets.push(s.charCodeAt(i) === 62 ? 1 : -1); // '>' = 62
    }
    return jets;
}

function solve(jets) {
    // Each rock is an array of 7-bit row masks from bottom to top (aligned at left=2)
    // Bit 6 is x=0 (leftmost), bit 0 is x=6 (rightmost)
    const rocks = [
        [0b0011110],
        [0b0001000, 0b0011100, 0b0001000],
        [0b0011100, 0b0000100, 0b0000100],
        [0b0010000, 0b0010000, 0b0010000, 0b0010000],
        [0b0011000, 0b0011000]
    ];

    const chamber = [];
    const seen = {};
    const target = 1000000000000;
    let jetIdx = 0;
    const numJets = jets.length;
    let extraHeight = 0;
    let rockNum = 0;

    while (rockNum < target) {
        const rType = rockNum % 5;
        const shape = rocks[rType];
        const rH = shape.length;
        const cur = shape.slice();
        let y = chamber.length + 3;

        while (true) {
            const dir = jets[jetIdx];
            jetIdx = (jetIdx + 1) % numJets;

            // Try horizontal push
            let canPush = true;
            for (let i = 0; i < rH; i++) {
                const row = cur[i];
                if (dir === -1) {
                    if ((row & 0b1000000) !== 0) { canPush = false; break; }
                    const shifted = row << 1;
                    if (y + i < chamber.length && (chamber[y + i] & shifted) !== 0) { canPush = false; break; }
                } else {
                    if ((row & 0b0000001) !== 0) { canPush = false; break; }
                    const shifted = row >> 1;
                    if (y + i < chamber.length && (chamber[y + i] & shifted) !== 0) { canPush = false; break; }
                }
            }
            if (canPush) {
                for (let i = 0; i < rH; i++) {
                    cur[i] = dir === -1 ? (cur[i] << 1) : (cur[i] >> 1);
                }
            }

            // Try fall
            let canFall = y > 0;
            if (canFall) {
                for (let i = 0; i < rH; i++) {
                    if (y - 1 + i < chamber.length && (chamber[y - 1 + i] & cur[i]) !== 0) {
                        canFall = false;
                        break;
                    }
                }
            }
            if (canFall) {
                y--;
            } else {
                for (let i = 0; i < rH; i++) {
                    const cy = y + i;
                    while (chamber.length <= cy) chamber.push(0);
                    chamber[cy] |= cur[i];
                }
                break;
            }
        }

        if (extraHeight === 0 && chamber.length >= 24) {
            let sig = rType + "," + jetIdx;
            const top = chamber.length;
            for (let k = 1; k <= 24; k++) {
                sig += "," + chamber[top - k];
            }
            if (seen[sig] !== undefined) {
                const prev = seen[sig];
                const prevRock = prev[0];
                const prevHeight = prev[1];
                const cycleLen = rockNum - prevRock;
                const cycleGain = chamber.length - prevHeight;
                const skips = Math.floor((target - 1 - rockNum) / cycleLen);
                if (skips > 0) {
                    extraHeight = skips * cycleGain;
                    rockNum += skips * cycleLen;
                }
            } else {
                seen[sig] = [rockNum, chamber.length];
            }
        }
        rockNum++;
    }
    return chamber.length + extraHeight;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
