console.log(typeof missing);
try { missing; } catch (error) { console.log(error.name); }
let called = false;
function argument() { called = true; return 0; }
try { missing(argument()); } catch (error) { console.log(error.name); }
console.log(called);
console.log((implicit = undefined) === implicit);
console.log(Object.hasOwn(globalThis, "implicit"));
console.log(implicit = 7);
console.log(globalThis.implicit);
console.log(delete implicit);
console.log(typeof implicit);
function strict() { "use strict"; absent = argument(); }
try { strict(); } catch (error) { console.log(error.name); }
console.log(called);
console.log(typeof absent);
