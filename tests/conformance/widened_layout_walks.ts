// A slot of one layout may hold a value of a wider one, which the prefix rule
// allows because the narrower layout's fields are the wider one's first. The
// properties past the prefix are still the value's own, so printing, writing
// JSON, enumerating and copying into a record go by the layout the value was
// made at, which its header says.

type P = { x: number };
function walk(p: P): string {
  const keys: string[] = [];
  for (const k in p) keys.push(k);
  console.log(p);
  const asRecord: Record<string, unknown> = p;
  const spread: Record<string, unknown> = { ...p };
  return JSON.stringify(p) + " " + Object.keys(p).join(",") + " " + keys.join(",") + " " +
    JSON.stringify(p, null, 1) + " " + JSON.stringify(p, (_k, v) => v) + " " +
    Object.keys(asRecord).join(",") + " " + JSON.stringify(spread);
}
const narrow = { x: 1, z: 2 };
console.log(walk(narrow));
console.log(walk({ x: 5 }));
const wide = { x: 3, y: "why", z: [1] };
console.log(walk(wide));

type Q = { a: number };
function values(q: Q): string {
  return JSON.stringify(Object.entries(q)) + JSON.stringify(Object.values(q));
}
const more = { a: 1, b: 2 };
console.log(values(more), values({ a: 5 }));
