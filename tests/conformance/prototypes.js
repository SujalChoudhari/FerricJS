const parent = {x: 4, hiddenByUndefined: undefined};
const child = Object.create(parent);
child.own = 7;
console.log(child.x);
console.log("hiddenByUndefined" in child);
console.log(Object.hasOwn(child, "x"));
console.log(Object.hasOwn(child, "own"));
console.log(Object.getPrototypeOf(child) === parent);
console.log(Object.getPrototypeOf(parent) === Object.prototype);
console.log(Object.getPrototypeOf(Object.prototype) === null);
parent.x = 5;
console.log(child.x);
child.x = 12;
console.log(parent.x);
console.log(Object.keys(child).join(","));

const isolated = Object.create(null);
console.log(Object.getPrototypeOf(isolated) === null);
console.log("x" in isolated);
Object.setPrototypeOf(isolated, child);
console.log(isolated.x);
try {
    Object.setPrototypeOf(parent, isolated);
} catch (error) {
    console.log(error.name);
}
console.log(Object.getPrototypeOf(parent) === Object.prototype);

const holes = [, undefined];
console.log(0 in holes);
console.log(1 in holes);
console.log(Object.hasOwn(holes, "length"));
