// Supply the same input host function when running the example under Node.
const fs = require("node:fs");
const path = require("node:path");
const source = path.resolve(process.argv[2]);
globalThis.readText = () => fs.readFileSync(
    process.argv[3] && process.argv[3] !== "-" ? process.argv[3] : 0, "utf8"
);
require(source);
