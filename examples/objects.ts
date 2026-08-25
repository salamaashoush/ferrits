interface Point { x: number; y: number; label: string; }

function show(p: Point): string { return p.label + "(" + p.x + ", " + p.y + ")"; }

const a: Point = { x: 1, y: 2, label: "a" };
const b: Point = { label: "b", y: 4, x: 3 };   // key order must not matter
console.log(show(a), show(b));

a.x = 10;
console.log("mutated:", show(a));

// anonymous object types
const pair = { first: "hello", second: 42 };
console.log(pair.first, pair.second);

// optional / null
interface Row { id: number; note: string | null; }
const rows: Row[] = [{ id: 1, note: "one" }, { id: 2, note: null }];
for (const r of rows) {
  if (r.note !== null) {
    console.log(r.id, "has note of length", r.note.length);
  } else {
    console.log(r.id, "has no note");
  }
}

let maybe: number | null = null;
console.log("maybe is null:", maybe === null);
maybe = 7;
if (maybe !== null) { console.log("maybe + 1 =", maybe + 1); }
