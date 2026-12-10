function increment(a, b) {
    "use strict";
    return this.base + a + b;
}
const receiver = {base: 4};
console.log(Object.getPrototypeOf(increment) === Function.prototype);
console.log(Object.getPrototypeOf(Function.prototype) === Object.prototype);
console.log(increment instanceof Function);
console.log(Function.prototype.isPrototypeOf(increment));
console.log(Function.prototype() === undefined);
console.log(increment.constructor === Function);
console.log(Error.constructor.length);
console.log(increment.call(receiver, 2, 3));
console.log(increment.apply(receiver, [2, 3]));
console.log(increment.apply(receiver, {0: 2, 1: 3, length: 2}));
console.log((() => 8).apply(null, null));
try {
    increment.apply(receiver, "23");
} catch (error) {
    console.log(error.constructor === TypeError);
}
