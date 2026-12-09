console.log(entry(4));
const same = entry;
console.log(same === entry);
console.log(same());

function entry(step) {
    let count = 0;
    const result = increment;
    increment(step);
    increment(2);
    return result(3);
    function increment(amount) {
        count = count + amount;
        return count;
    }
}

function parity(n) {
    return even(n);
    function even(value) {
        if (value === 0) return true;
        return odd(value - 1);
    }
    function odd(value) {
        if (value === 0) return false;
        return even(value - 1);
    }
}

console.log(parity(8));
console.log(parity(7));

function returnAfterMutation() {
    let value = 0;
    const first = addOne;
    addOne = function () { value += 10; };
    first();
    addOne();
    return value;
    function addOne() {
        value++;
    }
}
console.log(returnAfterMutation());
