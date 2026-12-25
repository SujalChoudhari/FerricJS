import { args, readStdin, writeStdout, writeStderr, exit } from "ferric:cli";
import { readText } from "ferric:fs";
import { parseCliArgs } from "./args.mjs";
import { processJsonLines } from "./records.mjs";
import { formatOutput } from "./format.mjs";

try {
  const options = parseCliArgs(args());
  const text = options.inputPath === "-" ? readStdin() : readText(options.inputPath);
  const result = processJsonLines(text, options.filterKey, options.filterValue);
  writeStdout(formatOutput(result));
} catch (error) {
  writeStderr("jsonl: " + error.message + "\n");
  exit(1);
}
