console.log(null == undefined);
console.log(null == false);
console.log(0 == -0);
console.log(NaN == NaN);
console.log("1" == true);
console.log((new Number(3)) == "3");
console.log((new Boolean(true)) == 1);
console.log([] == "");
console.log([1, [2, 3]] == "1,2,3");
const cyclic = [];
cyclic[0] = cyclic;
console.log(cyclic == "");
let calls = 0;
const object = {valueOf: function () { calls += 1; return 7; }};
console.log(object == object);
console.log(object == null);
console.log(object != 8);
console.log(calls);
const throwing = {valueOf: function () { throw "conversion"; }};
try { console.log(throwing == 1); }
catch (error) { console.log(error); }
const overridden = [1];
overridden.join = function () { return "custom"; };
console.log(overridden == "custom");
console.log([1, , [2, 3]].join("-"));
