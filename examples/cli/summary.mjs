import { args, exit, readStdin, writeStdout, writeStderr } from "ferric:cli";
import { readText } from "ferric:fs";
import { parse } from "ferric:csv";

try {
  const filenames = args();
  if (filenames.length > 1) throw new Error("usage: csv-summary [filename|-]");
  const filename = filenames[0];
  const rows = parse(filename && filename !== "-" ? readText(filename) : readStdin());
  if (rows.length === 0) throw new Error("CSV needs a header row");
  const [columns, ...data] = rows;
  writeStdout(JSON.stringify({ columns, rows: data.length }) + "\n");
} catch (error) {
  writeStderr("csv-summary: " + error.message + "\n");
  exit(1);
}
