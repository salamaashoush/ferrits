// Two declarations of one field list are one layout in memory, and a value
// of one is held in a slot of the other as it is. Where one of them keeps
// the order its values defined their properties in, both do, or the value
// is enumerated in the order the other declaration wrote its fields.

interface P { a?: number; b: number; }
type Q = { a?: number; b: number };

function show(p: P): string {
  return JSON.stringify(p) + " " + Object.keys(p).join(",");
}

const p: P = { b: 1 };
p.a = 2;
console.log(show(p));
const q: Q = { b: 4 };
const r: P = q;
r.a = 5;
console.log(show(r), JSON.stringify(q));
const list: Q[] = [{ a: 1, b: 2 }, { b: 3 }];
for (const x of list) console.log(show(x));
