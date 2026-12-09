import {counter, greeting} from "./counter.mjs";

console.log(greeting());
try {
    console.log(counter);
} catch (error) {
    console.log(error.name);
}

export function observe() {
    return counter;
}

import {ready} from "./counter.mjs";
console.log(typeof ready);
