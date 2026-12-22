import { readFileSync, writeSync } from "node:fs";
import { runCli } from "./command.mjs";

const decode = (bytes) => new TextDecoder("utf-8", {fatal: true, ignoreBOM: true}).decode(bytes);

process.exitCode = runCli({
    args: () => process.argv.slice(2),
    readStdin: () => decode(readFileSync(0)),
    readText: (path) => decode(readFileSync(path)),
    writeStderr: (text) => writeSync(2, text),
    writeStdout: (text) => writeSync(1, text),
});
