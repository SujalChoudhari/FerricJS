function counter(start) {
    let total = start;
    return {
        add: amount => {
            total += amount;
            return total;
        },
        value: function () {
            return total;
        }
    };
}
const first = counter(10);
const second = counter(20);
const add = first.add;
const alias = add;
console.log(add === alias);
console.log(add(2));
console.log(add(3));
const current = first.value;
const independent = second.value;
console.log(current());
console.log(independent());

const value = 10;
const shadow = value => () => value + 1;
console.log(shadow(4)());
const missing = value => value === undefined;
console.log(missing());
console.log(missing(6, 7));
console.log((n => n + 1)(12));

let caught = "";
try {
    const boom = () => { throw "from closure"; };
    boom();
} catch (error) {
    caught = error;
}
console.log(caught);

const saved = [];
for (let i = 0; i < 3; i++) {
    saved.push(() => i);
}
console.log(saved[0]() + ":" + saved[2]());

function lateCapture() {
    const read = () => later;
    try {
        read();
    } catch (error) {
        console.log(error.name);
    }
    let later = 17;
    return read;
}
console.log(lateCapture()());

const fixed = 19;
try {
    fixed = 20;
} catch (error) {
    console.log(error.name);
}
console.log(fixed);
{
    const fixed = 23;
    const get = () => fixed;
    console.log(get());
}
try {
    const missing = 0;
    missing();
} catch (error) {
    console.log(error.name);
}
