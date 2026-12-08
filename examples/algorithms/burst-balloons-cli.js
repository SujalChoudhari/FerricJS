// Standalone harness. Input is a line of space-separated integers.
const tokens = readText().trim().split(" ");
const nums = [];
let position = 0;
while (position < tokens.length) {
    if (tokens[position] !== "") nums.push(Number(tokens[position]));
    position = position + 1;
}
console.log(maxCoins(nums));
