// Advent of Code 2022 Day 16, Part 2: Proboscidea Volcanium
function parseInput(raw) {
    const lines = raw.trim().split("\n");
    const nameToId = {};
    const names = [];
    const rates = [];
    const adjNames = [];

    for (let i = 0; i < lines.length; i++) {
        const line = lines[i].trim();
        const words = line.replaceAll(",", "").replaceAll(";", "").split(" ");
        const name = words[1];
        const eqIdx = words[4].indexOf("=");
        const rate = Number(words[4].slice(eqIdx + 1));
        nameToId[name] = i;
        names.push(name);
        rates.push(rate);
        const neighbors = [];
        for (let w = 9; w < words.length; w++) {
            neighbors.push(words[w]);
        }
        adjNames.push(neighbors);
    }

    const n = names.length;
    const dist = [];
    for (let i = 0; i < n; i++) {
        const row = new Array(n).fill(10000);
        row[i] = 0;
        const nb = adjNames[i];
        for (let j = 0; j < nb.length; j++) {
            row[nameToId[nb[j]]] = 1;
        }
        dist.push(row);
    }

    for (let k = 0; k < n; k++) {
        for (let i = 0; i < n; i++) {
            for (let j = 0; j < n; j++) {
                const d = dist[i][k] + dist[k][j];
                if (d < dist[i][j]) dist[i][j] = d;
            }
        }
    }

    const useful = [];
    for (let i = 0; i < n; i++) {
        if (rates[i] > 0) useful.push(i);
    }
    const m = useful.length;
    const startId = nameToId["AA"];
    const startDist = [];
    const pairDist = [];
    const usefulRates = [];
    for (let i = 0; i < m; i++) {
        const ui = useful[i];
        startDist.push(dist[startId][ui]);
        usefulRates.push(rates[ui]);
        const row = [];
        for (let j = 0; j < m; j++) {
            row.push(dist[ui][useful[j]]);
        }
        pairDist.push(row);
    }
    return [m, startDist, pairDist, usefulRates];
}

function dfsValve(node, timeLeft, mask, score, m, pairDist, rates, best) {
    if (score > best[mask]) best[mask] = score;
    for (let next = 0; next < m; next++) {
        const bit = 1 << next;
        if ((mask & bit) !== 0) continue;
        const rem = timeLeft - pairDist[node][next] - 1;
        if (rem <= 0) continue;
        dfsValve(next, rem, mask | bit, score + rem * rates[next], m, pairDist, rates, best);
    }
}

function solve(data) {
    const m = data[0];
    const startDist = data[1];
    const pairDist = data[2];
    const rates = data[3];
    const maskCount = 1 << m;
    const best = new Array(maskCount).fill(0);

    for (let i = 0; i < m; i++) {
        const rem = 26 - startDist[i] - 1;
        if (rem > 0) {
            dfsValve(i, rem, 1 << i, rem * rates[i], m, pairDist, rates, best);
        }
    }

    // SOS DP (subset maximum) so best[mask] holds max score over all subsets of mask
    for (let i = 0; i < m; i++) {
        const bit = 1 << i;
        for (let mask = 0; mask < maskCount; mask++) {
            if ((mask & bit) !== 0) {
                const sub = best[mask ^ bit];
                if (sub > best[mask]) best[mask] = sub;
            }
        }
    }

    const allMask = maskCount - 1;
    let ans = 0;
    for (let mask = 0; mask < maskCount; mask++) {
        const total = best[mask] + best[allMask ^ mask];
        if (total > ans) ans = total;
    }
    return ans;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
