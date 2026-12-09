import {counter, increment, observe} from "./bridge.mjs";
import label from "./counter.mjs";
import "./observer.mjs";

console.log(label);
console.log(counter);
increment();
console.log(counter);
console.log(observe());

import * as all from "./counter.mjs";
import {state} from "./bridge.mjs";
console.log(state === all);
console.log(all.counter);
console.log(Object.keys(all).join(","));
try {
    all.counter = 100;
} catch (error) {
    console.log(error.name);
}

import {asyncCounter} from "./counter.mjs";
asyncCounter().then(value => console.log("async:" + value));

import {ready} from "./counter.mjs";
console.log(ready);
