export function summarize(text, field) {
    let records = 0;
    let matched = 0;
    const lines = text.split("\n");
    for (let index = 0; index < lines.length; index++) {
        const line = lines[index].trim();
        if (line.length === 0) continue;
        let record;
        try {
            record = JSON.parse(line);
        } catch {
            throw new Error("line " + (index + 1) + ": malformed JSON");
        }
        if (record === null || typeof record !== "object" || Array.isArray(record)) {
            throw new Error("line " + (index + 1) + ": expected a JSON object");
        }
        records++;
        if (field === null || Object.prototype.hasOwnProperty.call(record, field)) {
            matched++;
        }
    }
    return {records, matched};
}
