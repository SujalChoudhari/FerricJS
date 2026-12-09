// Anagram Grouping & Frequency Counting (Object hash map + char counts)
function parseInput(raw) {
    return raw.trim().split("\n");
}

function solve(words) {
    const groups = {};
    let maxGroup = 0;
    const counts = new Array(26).fill(0);

    for (let i = 0; i < words.length; i++) {
        const w = words[i].trim();
        for (let c = 0; c < 26; c++) counts[c] = 0;
        for (let j = 0; j < w.length; j++) {
            counts[w.charCodeAt(j) - 97]++;
        }
        let key = "";
        for (let c = 0; c < 26; c++) {
            key += counts[c] + ",";
        }
        const next = (groups[key] === undefined ? 0 : groups[key]) + 1;
        groups[key] = next;
        if (next > maxGroup) maxGroup = next;
    }
    return Object.keys(groups).length * 10000 + maxGroup;
}

const parsed = parseInput(readText());
const begin = performance.now();
const answer = solve(parsed);
const elapsed = performance.now() - begin;
console.log(answer);
console.log(elapsed);
