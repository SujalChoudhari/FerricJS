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
console.log("call" in increment);
console.log(((value) => value === undefined).apply(null, [,]));
function Factory() {}
Factory.prototype = Function.prototype;
const nonCallable = new Factory();
console.log(typeof nonCallable.call);
try { nonCallable.call(); } catch (error) { console.log(error.constructor === TypeError); }
const boxed = new String("abc");
console.log(boxed instanceof String);
console.log(Object.keys(boxed).join(","));
console.log(boxed[1] + ":" + boxed.length);
console.log(Object.hasOwn(boxed, "length"));
