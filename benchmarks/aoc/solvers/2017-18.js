// Advent of Code 2017 Day 18, Part 2: Duet
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const prog = [];
    for (let i = 0; i < lines.length; i++) {
        const parts = lines[i].trim().split(" ");
        const op = parts[0];
        const a = parts[1];
        const aIsNum = !((a.charCodeAt(0) >= 97 && a.charCodeAt(0) <= 122));
        const aVal = aIsNum ? Number(a) : a;
        let bIsNum = false;
        let bVal = 0;
        if (parts.length > 2) {
            const b = parts[2];
            bIsNum = !((b.charCodeAt(0) >= 97 && b.charCodeAt(0) <= 122));
            bVal = bIsNum ? Number(b) : b;
        }
        prog.push([op, aIsNum, aVal, bIsNum, bVal]);
    }
    return prog;
}

function getVal(regs, isNum, val) {
    if (isNum) return val;
    const r = regs[val];
    return r === undefined ? 0 : r;
}

function solve(prog) {
    const regs0 = { p: 0 };
    const regs1 = { p: 1 };
    const q0 = [];
    const q1 = [];
    let head0 = 0;
    let head1 = 0;
    let ip0 = 0;
    let ip1 = 0;
    let p1Sends = 0;
    const len = prog.length;

    while (true) {
        let progressed = false;

        while (ip0 >= 0 && ip0 < len) {
            const ins = prog[ip0];
            const op = ins[0];
            if (op === "snd") {
                q1.push(getVal(regs0, ins[1], ins[2]));
                ip0++;
                progressed = true;
            } else if (op === "rcv") {
                if (head0 < q0.length) {
                    regs0[ins[2]] = q0[head0++];
                    ip0++;
                    progressed = true;
                } else {
                    break;
                }
            } else if (op === "set") {
                regs0[ins[2]] = getVal(regs0, ins[3], ins[4]);
                ip0++;
                progressed = true;
            } else if (op === "add") {
                regs0[ins[2]] = getVal(regs0, false, ins[2]) + getVal(regs0, ins[3], ins[4]);
                ip0++;
                progressed = true;
            } else if (op === "mul") {
                regs0[ins[2]] = getVal(regs0, false, ins[2]) * getVal(regs0, ins[3], ins[4]);
                ip0++;
                progressed = true;
            } else if (op === "mod") {
                regs0[ins[2]] = getVal(regs0, false, ins[2]) % getVal(regs0, ins[3], ins[4]);
                ip0++;
                progressed = true;
            } else if (op === "jgz") {
                if (getVal(regs0, ins[1], ins[2]) > 0) {
                    ip0 += getVal(regs0, ins[3], ins[4]);
                } else {
                    ip0++;
                }
                progressed = true;
            }
        }

        while (ip1 >= 0 && ip1 < len) {
            const ins = prog[ip1];
            const op = ins[0];
            if (op === "snd") {
                q0.push(getVal(regs1, ins[1], ins[2]));
                p1Sends++;
                ip1++;
                progressed = true;
            } else if (op === "rcv") {
                if (head1 < q1.length) {
                    regs1[ins[2]] = q1[head1++];
                    ip1++;
                    progressed = true;
                } else {
                    break;
                }
            } else if (op === "set") {
                regs1[ins[2]] = getVal(regs1, ins[3], ins[4]);
                ip1++;
                progressed = true;
            } else if (op === "add") {
                regs1[ins[2]] = getVal(regs1, false, ins[2]) + getVal(regs1, ins[3], ins[4]);
                ip1++;
                progressed = true;
            } else if (op === "mul") {
                regs1[ins[2]] = getVal(regs1, false, ins[2]) * getVal(regs1, ins[3], ins[4]);
                ip1++;
                progressed = true;
            } else if (op === "mod") {
                regs1[ins[2]] = getVal(regs1, false, ins[2]) % getVal(regs1, ins[3], ins[4]);
                ip1++;
                progressed = true;
            } else if (op === "jgz") {
                if (getVal(regs1, ins[1], ins[2]) > 0) {
                    ip1 += getVal(regs1, ins[3], ins[4]);
                } else {
                    ip1++;
                }
                progressed = true;
            }
        }

        if (!progressed) break;
    }
    return p1Sends;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
