const root = new Error();
const marker = {};
const error = TypeError("wrong", {cause: marker});
console.log(root.toString());
console.log(error.toString());
console.log(String(error));
console.log(error instanceof Error);
console.log(error instanceof TypeError);
console.log(error.constructor === TypeError);
console.log(Object.getPrototypeOf(TypeError) === Error);
console.log(Object.getPrototypeOf(error) === TypeError.prototype);
console.log(Object.hasOwn(error, "cause"));
console.log(error.cause === marker);
console.log(Object.hasOwn(root, "message"));
console.log(Object.keys(error).length);
console.log(error.name);
error.name = "renamed";
console.log(error.toString());
try {
    const value = null;
    value.x;
} catch (failure) {
    console.log(failure instanceof TypeError);
    console.log(failure.constructor === TypeError);
}
console.log(Error.isError(error));
console.log(Error.isError(Object.create(Error.prototype)));
console.log(EvalError({toString() { return "custom"; }}).message);
const inheritedOptions = Object.create({cause: marker});
console.log(SyntaxError(undefined, inheritedOptions).cause === marker);
TypeError.prototype = {};
console.log(error instanceof TypeError);
try {
    (function () { "use strict"; TypeError.prototype = {}; })();
} catch (failure) {
    console.log(failure.constructor === TypeError);
}
error.message = {toString() { return "message"; }};
console.log(error.toString());
const promise = Promise.reject(error);
promise["then"](undefined, failure => console.log(failure === error));
