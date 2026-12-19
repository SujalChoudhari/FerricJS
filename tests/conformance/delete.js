const proto = { inherited: 6, shadow: 7 };
const object = Object.create(proto);
const alias = object;
object.shadow = 9;
object.first = 1;
object.second = 2;
console.log(delete alias.shadow);
console.log(object.shadow);
console.log(delete object.inherited);
console.log(object.inherited);
console.log(delete object.first);
object.first = 3;
const keys = Object.keys(object);
console.log(keys[0]);
console.log(keys[1]);

let calls = 0;
function key() {
    calls += 1;
    return "second";
}
console.log(delete (object[key()]));
console.log(calls);
console.log(delete (calls += 1));
console.log(calls);

const packed = [1, 2, 3];
const same = packed;
console.log(delete same[1]);
console.log(packed.length);
console.log(1 in packed);
console.log(delete packed.length);
same.label = "named";
same[1.5] = 4;
same[-1] = 5;
console.log("label" in packed);
console.log(Object.hasOwn(packed, "-1"));
console.log(packed[1.5]);
console.log(packed["-1"]);
console.log(Object.keys(packed).join(","));
console.log(delete packed.label);
console.log(delete same[1.5]);
console.log(Object.keys(packed).join(","));
console.log(packed.length);
same.push = function (value) { return this.length + value; };
console.log(packed.push(5));
console.log(delete same.push);
console.log(packed.push(5));
console.log(delete "abc"[0]);
const globalObject = this;
console.log(delete globalObject.Infinity);
console.log(globalObject.Infinity === Infinity);
function strictDeleteGlobal() {
    "use strict";
    return delete globalObject.NaN;
}
try {
    strictDeleteGlobal();
} catch (error) {
    console.log(error.name);
}

function constructor() {}
console.log(delete constructor.prototype);
console.log(delete calls);
function strictDeleteLength(array) {
    "use strict";
    return delete array.length;
}
try {
    strictDeleteLength(packed);
} catch (error) {
    console.log(error.name);
}
try {
    delete (null)[key()];
} catch (error) {
    console.log(error.name);
}
console.log(calls);

let conversions = 0;
const extent = {
    valueOf: function () {
        conversions += 1;
        packed.length = 1;
        return 3;
    }
};
console.log((packed.length = extent) === extent);
console.log(conversions);
console.log(packed.length);
console.log(1 in packed);
try {
    packed.length = 1.5;
} catch (error) {
    console.log(error.name);
}
console.log(packed.length);
