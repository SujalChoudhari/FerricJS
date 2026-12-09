// Advent of Code 2015 Day 22, Part 2: Wizard Simulator 20XX (Hard Mode)
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    let bossHp = 0;
    let bossDmg = 0;
    for (let i = 0; i < lines.length; i++) {
        const parts = lines[i].trim().split(": ");
        if (parts[0] === "Hit Points") bossHp = Number(parts[1]);
        if (parts[0] === "Damage") bossDmg = Number(parts[1]);
    }
    return [bossHp, bossDmg];
}

function heapPush(heap, node) {
    heap.push(node);
    let idx = heap.length - 1;
    while (idx > 0) {
        const parent = (idx - 1) >> 1;
        if (heap[parent][0] <= heap[idx][0]) break;
        const tmp = heap[parent];
        heap[parent] = heap[idx];
        heap[idx] = tmp;
        idx = parent;
    }
}

function heapPop(heap) {
    const top = heap[0];
    const last = heap.pop();
    if (heap.length > 0) {
        heap[0] = last;
        let idx = 0;
        const len = heap.length;
        while (true) {
            const left = idx * 2 + 1;
            const right = left + 1;
            let smallest = idx;
            if (left < len && heap[left][0] < heap[smallest][0]) smallest = left;
            if (right < len && heap[right][0] < heap[smallest][0]) smallest = right;
            if (smallest === idx) break;
            const tmp = heap[idx];
            heap[idx] = heap[smallest];
            heap[smallest] = tmp;
            idx = smallest;
        }
    }
    return top;
}

function solve(input) {
    const initBossHp = input[0];
    const bossDmg = input[1];
    const heap = [[0, 50, 500, initBossHp, 0, 0, 0]];
    const best = {};
    const costs = [53, 73, 113, 173, 229];

    while (heap.length > 0) {
        const cur = heapPop(heap);
        const spent = cur[0];
        let hp = cur[1] - 1; // Part 2 hard mode
        if (hp <= 0) continue;

        let mana = cur[2];
        let bossHp = cur[3];
        let shield = cur[4];
        let poison = cur[5];
        let recharge = cur[6];

        if (shield > 0) shield -= 1;
        if (poison > 0) {
            bossHp -= 3;
            poison -= 1;
        }
        if (recharge > 0) {
            mana += 101;
            recharge -= 1;
        }
        if (bossHp <= 0) return spent;

        const key = hp + "," + mana + "," + bossHp + "," + shield + "," + poison + "," + recharge;
        if (best[key] !== undefined && best[key] <= spent) continue;
        best[key] = spent;

        for (let spell = 0; spell < 5; spell++) {
            const cost = costs[spell];
            if (mana < cost) continue;
            if (spell === 2 && shield > 0) continue;
            if (spell === 3 && poison > 0) continue;
            if (spell === 4 && recharge > 0) continue;

            let nSpent = spent + cost;
            let nHp = hp;
            let nMana = mana - cost;
            let nBoss = bossHp;
            let nShield = shield;
            let nPoison = poison;
            let nRecharge = recharge;

            if (spell === 0) nBoss -= 4;
            else if (spell === 1) { nBoss -= 2; nHp += 2; }
            else if (spell === 2) nShield = 6;
            else if (spell === 3) nPoison = 6;
            else nRecharge = 5;

            if (nBoss <= 0) return nSpent;

            // Boss turn
            const armor = nShield > 0 ? 7 : 0;
            if (nShield > 0) nShield -= 1;
            if (nPoison > 0) {
                nBoss -= 3;
                nPoison -= 1;
            }
            if (nRecharge > 0) {
                nMana += 101;
                nRecharge -= 1;
            }
            if (nBoss <= 0) return nSpent;

            const dmg = bossDmg - armor;
            nHp -= dmg > 1 ? dmg : 1;
            if (nHp > 0) {
                heapPush(heap, [nSpent, nHp, nMana, nBoss, nShield, nPoison, nRecharge]);
            }
        }
    }
    return -1;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
