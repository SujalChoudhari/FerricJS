function Counter(value) {
    if (new.target === undefined) return "call";
    this.value = value;
    this.target = () => new.target;
    return 99;
}
Counter.prototype.read = function () { return this.value; };
const first = new Counter(7);
console.log(Counter(1));
console.log(first.read());
console.log(first.target() === Counter);
console.log(first instanceof Counter);
console.log(1 instanceof Counter);
console.log(first.constructor === Counter);
console.log(Object.keys(Counter).length);
console.log(Object.keys(Counter.prototype).join(","));

Counter.marker = 3;
console.log(Object.keys(Counter).join(","));
console.log(Counter.marker);

Counter.prototype = { read() { return this.value + 1; } };
const second = new Counter(8);
console.log(second.read());
console.log(first instanceof Counter);
console.log(second instanceof Counter);

function Override() { return [5]; }
console.log((new Override())[0]);

Counter.prototype = null;
const third = new Counter(9);
console.log(Object.getPrototypeOf(third) === Object.prototype);
try {
    console.log(third instanceof Counter);
} catch (error) {
    console.log(error.name);
}
try {
    new (() => 1)();
} catch (error) {
    console.log(error.name);
}
try {
    new second.read();
} catch (error) {
    console.log(error.name);
}
