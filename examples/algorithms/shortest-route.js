// Advent of Code 2015 Day 9, Part 1. Accumulate each route as it is built.
function search(distances, available, previous, remaining, total) {
    if (remaining === 0) return total;
    let best = Infinity;
    let index = 0;
    const last = remaining - 1;
    while (index < remaining) {
        const next = available[index];
        let edge = 0;
        if (previous >= 0) edge = distances[previous][next];
        if (edge !== undefined) {
            // Swap the chosen city out of the active prefix, then restore it.
            available[index] = available[last];
            available[last] = next;
            const length = search(distances, available, next, last, total + edge);
            available[last] = available[index];
            available[index] = next;
            if (length < best) best = length;
        }
        index = index + 1;
    }
    return best;
}

function city(name, indices, distances) {
    const key = "city:" + name;
    if (indices[key] === undefined) {
        indices[key] = distances.length;
        distances.push([]);
    }
    return indices[key];
}

function shortestRoute(input) {
    const indices = {};
    const distances = [];
    const lines = input.trim().split("\n");
    let line = 0;
    while (line < lines.length) {
        const parts = lines[line].trim().split(" ");
        if (parts.length !== 5 || parts[1] !== "to" || parts[3] !== "=") {
            throw "invalid route description";
        }
        const from = city(parts[0], indices, distances);
        const to = city(parts[2], indices, distances);
        const distance = Number(parts[4]);
        if (distance !== distance || distance < 0 || distance === Infinity) {
            throw "invalid route distance";
        }
        distances[from][to] = distance;
        distances[to][from] = distance;
        line = line + 1;
    }
    const available = [];
    let index = 0;
    while (index < distances.length) {
        available.push(index);
        index = index + 1;
    }
    return search(distances, available, -1, distances.length, 0);
}

console.log(shortestRoute(readText()));
