// What `tsc` emits for `const seen: string[] = []` and the two containers
// beside it: the annotation is gone and nothing left says what they hold.
export function tally(words) {
  const seen = [];
  const counts = new Map();
  const unique = new Set();
  for (const w of words) {
    unique.add(w);
    counts.set(w, (counts.get(w) ?? 0) + 1);
  }
  for (const w of unique) {
    seen.push(`${w}=${String(counts.get(w) ?? 0)}`);
  }
  return seen.join(",");
}
