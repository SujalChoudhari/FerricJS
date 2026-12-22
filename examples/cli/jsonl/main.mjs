import { args, exit, readStdin, writeStderr, writeStdout } from "ferric:cli";
import { readText } from "ferric:fs";
import { runCli } from "./command.mjs";

const status = runCli({args, readStdin, readText, writeStderr, writeStdout});
if (status !== 0) exit(status);
