const parent = {x: 1};
const object = Object.create(parent);
object.own = 2;
console.log(Object.isExtensible(object));
console.log(Object.preventExtensions(object) === object);
console.log(Object.isExtensible(object));
console.log(Object.setPrototypeOf(object, parent) === object);
try {
    Object.setPrototypeOf(object, {});
} catch (error) {
    console.log(error.name);
}
object.x = 3;
console.log(object.x);
console.log(Object.hasOwn(object, "x"));
object.own = 4;
console.log(object.own);
try {
    Object.defineProperty(object, "added", {value: 5});
} catch (error) {
    console.log(error.name);
}
function strictAdd(target) {
    "use strict";
    target.added = 4;
}
try {
    strictAdd(object);
} catch (error) {
    console.log(error.name);
}
console.log(Object.isSealed(object));
console.log(Object.seal(object) === object);
console.log(Object.isSealed(object));
console.log(Object.isFrozen(object));
console.log(delete object.own);
object.own = 6;
console.log(object.own);
console.log(Object.freeze(object) === object);
console.log(Object.isFrozen(object));
object.own = 7;
console.log(object.own);
const frozen = Object.freeze(function () {});
console.log(Object.isFrozen(frozen));
console.log(Object.getOwnPropertyDescriptor(frozen, "prototype").writable);
console.log(Object.freeze("a"));
console.log(Object.isFrozen("a"));
console.log(Object.setPrototypeOf(5, []));
