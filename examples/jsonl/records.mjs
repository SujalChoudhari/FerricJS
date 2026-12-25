export function processJsonLines(text, filterKey, filterValue) {
  const lines = text.split(/\r?\n/);
  const matched = [];
  let total = 0;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (line.length === 0) {
      continue;
    }
    total++;
    let record;
    try {
      record = JSON.parse(line);
    } catch (err) {
      throw new Error("malformed JSON at record " + total + ": " + err.message);
    }
    if (filterKey === null || String(record[filterKey]) === filterValue) {
      matched.push(record);
    }
  }

  return { total, matched };
}
