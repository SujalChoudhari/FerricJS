const source = {};
Object.defineProperty(source, "first", {enumerable: true, get: function () {
    delete source.second;
    Object.defineProperty(source, "third", {enumerable: false});
    source.added = 4;
    return 1;
}});
source.second = 2;
source.third = 3;
console.log(JSON.stringify(Object.entries(source)));
console.log(JSON.stringify(Object.values("abc")));
console.log(Object.keys(source).join(","));

const target = {};
let received = 0;
Object.defineProperty(target, "first", {set: function (value) { received = value; }});
Object.preventExtensions(target);
console.log(Object.assign(target, null, {first: 7}, undefined) === target);
console.log(received);
try {
    Object.assign(target, {other: 9});
} catch (error) {
    console.log(error.name);
}

const untouched = {};
try {
    Object.defineProperties(untouched, {valid: {value: 1}, invalid: null});
} catch (error) {
    console.log(error.name);
    console.log(Object.hasOwn(untouched, "valid"));
}
const created = Object.create(null, {item: {value: 14, enumerable: true}});
console.log(Object.getPrototypeOf(created) === null);
console.log(created.item);
const descriptors = Object.getOwnPropertyDescriptors(source);
console.log(Object.keys(descriptors).join(","));
console.log(typeof descriptors.first.get);
console.log(descriptors.third.enumerable);
console.log(JSON.stringify(Object.getOwnPropertyDescriptors("a")));
