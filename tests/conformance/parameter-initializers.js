let fallback = 10;
function defaults(a = fallback, b = a + 1, ...tail) {
    console.log(a + ":" + b + ":" + tail.length + ":" + tail[0] + ":" + tail[1]);
}
defaults();
defaults(null);
defaults(undefined, 8, "first", "second");
fallback = 20;
defaults();

const arrow = (value = fallback, ...rest) => value + rest.length;
console.log(arrow(undefined, 1, 2));

function separate(a = 1, capture = () => a) {
    var a = 2;
    console.log(a + ":" + capture());
}
separate();

let fromOuter = 5;
function bodyScope(value = fromOuter) {
    var fromOuter = 6;
    console.log(value + ":" + fromOuter);
}
bodyScope();

function later(a = b, b = 2) {
    return a + b;
}
try {
    later();
} catch (error) {
    console.log(error.name);
}
console.log(later(3));

async function rejected(value = value) {
    return value;
}
rejected().catch((error) => console.log(error.name));
console.log("after invocation");
