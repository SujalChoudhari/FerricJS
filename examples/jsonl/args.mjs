export function parseCliArgs(argv) {
  let filterKey = null;
  let filterValue = null;
  let inputPath = "-";

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--filter") {
      const spec = argv[i + 1];
      if (spec === undefined) {
        throw new Error("missing value for --filter (expected key=value)");
      }
      i++;
      const eq = spec.indexOf("=");
      if (eq <= 0) {
        throw new Error("invalid --filter format (expected key=value)");
      }
      filterKey = spec.slice(0, eq);
      filterValue = spec.slice(eq + 1);
    } else if (arg.startsWith("--filter=")) {
      const spec = arg.slice("--filter=".length);
      const eq = spec.indexOf("=");
      if (eq <= 0) {
        throw new Error("invalid --filter format (expected key=value)");
      }
      filterKey = spec.slice(0, eq);
      filterValue = spec.slice(eq + 1);
    } else if (arg.startsWith("-") && arg !== "-") {
      throw new Error("unknown option: " + arg);
    } else {
      inputPath = arg;
    }
  }

  return { filterKey, filterValue, inputPath };
}
