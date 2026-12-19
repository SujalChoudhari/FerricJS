const array = [0, 1, 2];
Object.defineProperty(array, "1", {writable: false, enumerable: false, configurable: false});
array[1] = 7;
console.log(array[1]);
console.log(Object.keys(array).join(","));
console.log(Object.getOwnPropertyNames(array).join(","));
console.log(delete array[1]);
array.length = 0;
console.log(array.length);
console.log(array[0]);
console.log(Object.hasOwn(array, 2));

let amount = 3;
const accessor = [0, 1];
Object.defineProperty(accessor, "0", {
    get: function () { return amount; },
    set: function (value) { amount = value; }
});
console.log(accessor[0]);
accessor[0] = 4;
console.log(accessor.slice(0).join(","));
accessor.fill(5, 0, 1);
console.log(accessor[0]);
console.log(accessor.includes(5));
console.log(accessor.indexOf(5));
console.log(accessor.pop());
console.log(accessor.shift());

const result = JSON.parse("[1, 2]", function (key, value) {
    if (key === "0") {
        Object.defineProperty(this, "1", {configurable: false});
    }
    if (key === "1") return 8;
    return value;
});
console.log(result[1]);

const locked = [1, 2, 3];
Object.defineProperty(locked, "1", {configurable: false});
try { Object.defineProperty(locked, "length", {value: 0, writable: false}); }
catch (error) { console.log(error.name); }
console.log(locked.length);
console.log(Object.getOwnPropertyDescriptor(locked, "length").writable);
try { locked.push(4); } catch (error) { console.log(error.name); }
console.log(Object.hasOwn(locked, 2));

const frozen = [1, , 3];
console.log(Object.freeze(frozen) === frozen);
frozen[0] = 2;
frozen[1] = 4;
console.log(frozen.join(","));
console.log(Object.isFrozen(frozen));
console.log(Object.isSealed(frozen));
console.log(Object.isExtensible(frozen));
const sealed = Object.seal([1, 2]);
sealed[0] = 8;
console.log(sealed[0]);
console.log(Object.isFrozen(sealed));
try { sealed.pop(); } catch (error) { console.log(error.name); }
console.log(sealed.length);
