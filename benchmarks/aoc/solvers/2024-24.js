// Advent of Code 2024 Day 24, Part 2: Crossed Wires
function parseInput(raw) {
    const blocks = raw.trim().split("\n\n");
    const gateLines = blocks[1].trim().split("\n");
    const gates = [];
    for (let i = 0; i < gateLines.length; i++) {
        const parts = gateLines[i].trim().split(" ");
        gates.push([parts[0], parts[1], parts[2], parts[4]]);
    }
    return gates;
}

function isInputWire(w) {
    const c = w.charCodeAt(0);
    return c === 120 || c === 121; // 'x' or 'y'
}

function solve(gates) {
    let highestZ = "z00";
    for (let i = 0; i < gates.length; i++) {
        const out = gates[i][3];
        if (out.charCodeAt(0) === 122 && out > highestZ) {
            highestZ = out;
        }
    }

    const wrong = {};
    for (let i = 0; i < gates.length; i++) {
        const g = gates[i];
        const a = g[0];
        const op = g[1];
        const b = g[2];
        const out = g[3];

        if (out.charCodeAt(0) === 122 && op !== "XOR" && out !== highestZ) {
            wrong[out] = true;
        }
        if (op === "XOR" && !isInputWire(a) && !isInputWire(b) && out.charCodeAt(0) !== 122) {
            wrong[out] = true;
        }
        if (op === "AND" && a !== "x00" && b !== "x00") {
            for (let j = 0; j < gates.length; j++) {
                const g2 = gates[j];
                if ((g2[0] === out || g2[2] === out) && g2[1] !== "OR") {
                    wrong[out] = true;
                }
            }
        }
        if (op === "XOR") {
            for (let j = 0; j < gates.length; j++) {
                const g2 = gates[j];
                if ((g2[0] === out || g2[2] === out) && g2[1] === "OR") {
                    wrong[out] = true;
                }
            }
        }
    }

    const keys = Object.keys(wrong);
    // Insertion sort lexicographically
    for (let i = 1; i < keys.length; i++) {
        const k = keys[i];
        let j = i - 1;
        while (j >= 0 && keys[j] > k) {
            keys[j + 1] = keys[j];
            j--;
        }
        keys[j + 1] = k;
    }
    return keys.join(",");
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
