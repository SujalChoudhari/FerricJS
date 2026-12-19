let calls = 0;
const prototype = {
    get x() { calls += 1; return this.backing; },
    set x(value) { calls += 1; this.backing = value; }
};
const child = Object.create(prototype);
child.backing = 2;
Object.preventExtensions(child);
console.log("x" in child);
console.log(calls);
console.log(child.x);
child.x = 7;
console.log(child.x);
console.log(calls);
const descriptor = Object.getOwnPropertyDescriptor(prototype, "x");
console.log(typeof descriptor.get);
console.log(typeof descriptor.set);
console.log(descriptor.enumerable);
console.log("value" in descriptor);
Object.freeze(prototype);
child.x = 8;
console.log(child.x);
console.log(Object.isFrozen(prototype));
const noisy = {};
Object.defineProperty(noisy, "x", {
    get: function () { throw "getter"; },
    configurable: true
});
try { console.log(noisy.x); } catch (error) { console.log(error); }
Object.defineProperty(noisy, "x", {value: 9});
console.log(noisy.x);
Object.defineProperty(noisy, "y", {get: function () { return this.x; }});
try { Object.defineProperty(noisy, "y", {get: undefined}); }
catch (error) { console.log(error.name); }
console.log(noisy.y);
Object.defineProperty(Array.prototype, 1, {
    get: function () { return this[0] + 1; },
    set: function (value) { this[0] = value; },
    configurable: true
});
const array = [5, , 6];
const before = array[1];
array[1] = 9;
const after = array[1];
delete Array.prototype[1];
console.log(before);
console.log(after);
console.log(Object.hasOwn(array, 1));
const legacy = {};
legacy.__proto__ = prototype;
console.log(legacy.__proto__ === prototype);
const noPrototype = Object.create(null);
noPrototype.__proto__ = 5;
console.log(Object.hasOwn(noPrototype, "__proto__"));
console.log(noPrototype.__proto__);
