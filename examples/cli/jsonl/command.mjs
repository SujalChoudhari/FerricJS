import { summarize } from "./summary.mjs";

const usage = "Usage: jsonl-summary [--field KEY] [FILE|-]\n";

export function runCli(host) {
    let path = null;
    let field = null;
    try {
        const args = host.args();
        for (let index = 0; index < args.length; index++) {
            const arg = args[index];
            if (arg === "--help") {
                host.writeStdout(usage);
                return 0;
            }
            if (arg === "--field" && field === null && index + 1 < args.length) {
                field = args[++index];
            } else if (path === null && (arg === "-" || !arg.startsWith("-"))) {
                path = arg;
            } else {
                throw new Error("unexpected argument " + arg);
            }
        }
        const input = path === null || path === "-" ? host.readStdin() : host.readText(path);
        host.writeStdout(JSON.stringify(summarize(input, field)) + "\n");
        return 0;
    } catch (error) {
        host.writeStderr("jsonl-summary: " + error.message + "\n");
        return 1;
    }
}
