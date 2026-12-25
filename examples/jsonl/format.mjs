export function formatOutput(result) {
  let out = "";
  for (let i = 0; i < result.matched.length; i++) {
    out += JSON.stringify(result.matched[i]) + "\n";
  }
  out += "Summary: " + result.matched.length + " matched / " + result.total + " total\n";
  return out;
}
