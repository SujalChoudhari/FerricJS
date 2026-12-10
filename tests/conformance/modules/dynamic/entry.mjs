import * as shared from "./shared.mjs";
console.log("entry");
const a = import("./lazy.mjs");
const b = import("./lazy.mjs");
console.log("queued");
const first = await a;
const second = await b;
console.log(first === second);
console.log(first.answer);
const name = "./shared.mjs";
console.log(await import(name) === shared);
let firstError;
try {
    await import("./broken.mjs");
} catch (error) {
    firstError = error;
}
try {
    await import("./broken.mjs");
} catch (error) {
    console.log(error === firstError);
}
try {
    await import("./missing.mjs");
} catch (error) {
    console.log("missing rejected:" + (typeof error.name === "string"));
}
