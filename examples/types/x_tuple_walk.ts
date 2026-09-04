// A tuple whose positions agree about their type is walked and spread like
// the list it is. `for...of` and a spread each bind one type, so this is the
// one the positions all are; where they disagree the walk is refused naming
// two of them.
const widths = ["long", "short", "narrow"] as const;
for (const w of widths) {
  console.log(w, w.length);
}

const point: [number, number, number] = [1, 2, 3];
let total = 0;
for (const n of point) {
  total += n;
}
console.log(total);

console.log([...widths, "full"].join(","));
console.log([...point].length);

const nested: [string[], string[]] = [["a"], ["b", "c"]];
for (const group of nested) {
  console.log(group.join("-"));
}
