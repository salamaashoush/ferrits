// A discriminated union goes into another told apart by the same field where
// each member goes into the member its literal names, as itself or with its
// fields widened: `value: 1 | 2` into `value: number` is the same object, so
// `===` holds and the dispatch reads it as the wider member. Printing or
// writing one as JSON prints whichever member it holds.

type Narrow = { kind: "num"; value: 1 | 2 } | { kind: "str"; value: "a" | "b"; extra: boolean } | { kind: "none" };
type Wide = { kind: "num"; value: number } | { kind: "str"; value: string; extra: boolean } | { kind: "none" };

function describe(w: Wide): string {
  switch (w.kind) {
    case "num":
      return `num ${w.value + 1}`;
    case "str":
      return `str ${w.value.toUpperCase()} ${w.extra}`;
    case "none":
      return "none";
  }
}

const all: Narrow[] = [{ kind: "num", value: 2 }, { kind: "str", value: "b", extra: true }, { kind: "none" }];
for (const n of all) {
  const w: Wide = n;
  console.log(describe(n), describe(w), w === n, "extra" in w, "value" in w, JSON.stringify(w));
  console.log(w, n, JSON.stringify({ held: w }));
}
let held: Wide = { kind: "num", value: 10 };
console.log(describe(held));
held = all[1]!;
console.log(describe(held), held.kind);
const pick = (i: number): Narrow => all[i % all.length]!;
const list: Wide[] = [];
for (let i = 0; i < 6; i++) list.push(pick(i));
console.log(list.map(describe).join("|"), list);

type Shape = { type: "circle"; r: number } | { type: "square"; side: number };
const shapes: Shape[] = [{ type: "circle", r: 1 }, { type: "square", side: 2 }];
console.log(shapes, JSON.stringify(shapes));
