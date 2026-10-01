interface Bin { weight: number; files: string[] }
let parts: Bin[] = [{ weight: 3, files: ["a"] }, { weight: 1, files: ["b"] }, { weight: 2, files: [] }];
parts.sort((a, b) => a.weight - b.weight);
while (parts.length > 1) {
  const [small, into] = parts as [Bin, Bin, ...Bin[]];
  into.files.push(...small.files);
  into.weight += small.weight;
  parts = parts.slice(1);
}
console.log(JSON.stringify(parts));
const m = /^(!*)(\w+)?/.exec("!!abc");
if (m) {
  const [whole, bangs, word] = m;
  console.log(whole.length, bangs, word);
}
console.log(/^!*/.exec("!!x")![0].length);
interface Summary { packages: number; warnings: string[] }
function ok(state: { summary?: Summary }): boolean {
  return typeof state.summary?.packages === "number" && Array.isArray(state.summary.warnings);
}
console.log(ok({}), ok({ summary: { packages: 1, warnings: [] } }));
