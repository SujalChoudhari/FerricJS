import { ratio, label, reverse, positive } from "rust:my_stats";

const input = new Uint8Array([99, 1, 2, 3, 88]);
const result = reverse(input.subarray(1, 4));
result[0] = 7;

console.log(JSON.stringify({
  ratio: ratio(9, 3),
  label: label("verified", true),
  positive: positive(1),
  bytes: Array.from(result),
  original: Array.from(input)
}));

try {
  ratio(3, 0);
} catch (error) {
  console.log(error.message);
}
