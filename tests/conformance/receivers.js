function read() {
    "use strict";
    return this;
}
const obj = {value: 3, read: read, push: read};
const inherited = Object.create(obj);
const name = "read";
console.log(obj.read() === obj);
console.log(inherited[name]() === inherited);
console.log((obj.read)() === obj);
console.log(obj.push() === obj);
console.log(read() === undefined);

function sloppy() {
    return this;
}
console.log(sloppy() === globalThis);
console.log(sloppy() === this);

const capture = {withArrow: function () {
    "use strict";
    return () => this;
}};
const arrow = capture.withArrow();
console.log(arrow() === capture);

const hold = {capture: read};
function replace() {
    hold.capture = function () { return 0; };
}
console.log(hold.capture(replace()) === hold);
console.log(hold.capture() === 0);

async function afterAwait() {
    "use strict";
    await 0;
    console.log(this.value);
}
obj.after = afterAwait;
obj.after();
Promise.resolve({ value: 4, then: function (resolve) {
    resolve(this.value);
}}).then(value => console.log(value));
