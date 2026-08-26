// Arrays, maps and sets churned hard enough that a reference counting mistake
// shows up as a wrong answer rather than only as a leak. Every container here
// outlives at least one of the values it holds, or is outlived by one.
function words(n: number): string[] {
  const out: string[] = [];
  for (let i = 0; i < n; i++) out.push("w" + String(i));
  return out;
}

function index(xs: string[]): Map<string, string[]> {
  const m = new Map<string, string[]>();
  for (const w of xs) {
    const key = w.slice(0, 2);
    const bucket = m.get(key);
    if (bucket === undefined) m.set(key, [w]);
    else bucket.push(w);
  }
  return m;
}

let checksum = 0;
for (let round = 0; round < 200; round++) {
  const xs = words(12);
  const head = xs.slice(0, 4);
  const both = head.concat(xs);
  const kept = both.filter((w) => w.length > 2);
  const upper = kept.map((w) => w.toUpperCase());
  checksum += both.length + kept.length + upper.length;

  const last = xs.pop();
  if (last !== undefined) checksum += last.length;
  const first = xs.shift();
  if (first !== undefined) checksum += first.length;

  const m = index(xs);
  for (const key of m.keys()) checksum += key.length;
  for (const bucket of m.values()) checksum += bucket.length;
  const w1 = m.get("w1");
  checksum += w1 === undefined ? 0 : w1.length;
  m.delete("w1");
  checksum += m.size;

  const seen = new Set<string>();
  for (const w of xs) seen.add(w.slice(0, 2));
  for (const s of seen.values()) checksum += s.length;
  checksum += seen.size;

  const grid: string[][] = [];
  for (let i = 0; i < 3; i++) grid.push(words(3));
  for (const row of grid) checksum += row.join("-").length;
}
console.log("checksum:", checksum);

const sample = words(5);
console.log("joined:", sample.join(","));
console.log("sorted:", sample.slice().sort().join(","));
console.log("split:", "a,bb,ccc".split(",").length, "padded:", "7".padStart(4, "0"));

const counts = new Map<string, number>();
for (const w of ["a", "b", "a", "c", "a", "b"]) {
  counts.set(w, (counts.get(w) ?? 0) + 1);
}
const keys: string[] = [];
for (const k of counts.keys()) keys.push(k);
console.log("counts:", keys.map((k) => k + "=" + String(counts.get(k) ?? 0)).join(" "));
