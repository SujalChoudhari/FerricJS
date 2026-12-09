console.log("value=" + 7);
console.log(3 * "4");
console.log(+" 42 ");
console.log(+"not a number");
console.log(1 / 0);
console.log(-0);
console.log(1 / -0);
function reciprocalOfNegation(value) {
    return 1 / -value;
}
console.log(reciprocalOfNegation(0));
console.log(reciprocalOfNegation(2));
console.log(0 / 0);

const order = [];
function record(order, value) {
    order.push(value);
    return value;
}
function combine(left, right) {
    return left * 10 + right;
}
console.log(combine(record(order, 1), record(order, 2)));
false && record(order, 3);
true || record(order, 4);
console.log(order.length);
console.log(order[0] + ":" + order[1]);

const item = {samples: [5], label: "before"};
const alias = item;
const samples = alias.samples;
samples[0] = 9;
samples.push(11);
alias.label = "after";
console.log(item.samples === samples);
console.log(item.samples[0] + ":" + item.samples[1]);
console.log(item.label);

const packed = [2, 3];
const packedAlias = packed;
packedAlias[0] = "changed";
packedAlias[4] = 8;
console.log(packed === packedAlias);
console.log(packed[0] + "!");
console.log(packed[4]);
