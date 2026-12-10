const sparse = [1, , 3];
const mapped = Array.prototype.map.call(sparse, function (value, index, receiver) {
    "use strict";
    return this.delta + value + index + receiver.length;
}, {delta: 5});
console.log(JSON.stringify(mapped));
console.log(1 in mapped);
console.log(Array.prototype.map.call({0: 4, 2: false, length: 3}, String).join("|"));
console.log(Object.prototype.toString.call(undefined));
console.log(Object.prototype.toString.call([]));
console.log(Object.prototype.toString.call(1));
console.log(JSON.stringify({2: "second", 1: "first", skip: undefined, text: "\ud800\n\t\u0000😀"}));
console.log(JSON.stringify({value: {toJSON(key) { return key; }}}));
console.log(JSON.stringify([undefined, NaN, Infinity, -0]));
console.log(JSON.stringify(undefined) === undefined);
const cyclic = {};
cyclic.self = cyclic;
try {
    JSON.stringify(cyclic);
} catch (error) {
    console.log(error.name);
}
