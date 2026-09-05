// `object` says a value is not a primitive and says nothing else, so it is the
// cell `unknown` already is with its four primitive tags taken away: an array,
// a record, and the described box that carries everything else beside the
// identity of its type. Answering `unknown` instead would accept
// `const x: object = 5`, which `tsc` rejects, and `examples/types/object_primitive.ts`
// is the other half of this pair.
//
// The box is also where the identity lives. Widening a value into one is an
// allocation, so a comparison that tagged the other side to match would be
// comparing two addresses that are never the same: `u === e` answered false
// for the `e` the line above had put in `u`. The comparison reads the box.

class Point {
  x: number;
  constructor(x: number) {
    this.x = x;
  }
}

const arr: object = [1, 2, 3];
const rec: object = { k: 1 };
const pt: object = new Point(7);
const dt: object = new Date(0);

console.log(typeof arr, typeof rec, typeof pt, typeof dt);
console.log(Array.isArray(arr), Array.isArray(rec), Array.isArray(pt));

function what(o: object): string {
  if (Array.isArray(o)) {
    return "array:" + o.length;
  }
  if (o instanceof Date) {
    return "date:" + o.getTime();
  }
  if (o instanceof Point) {
    return "point:" + o.x;
  }
  return "other";
}

console.log(what(arr), what(rec), what(pt), what(dt));

const list: object[] = [new Point(1), new Date(5), [9, 9]];
for (const o of list) {
  console.log(what(o));
}

// Identity survives the box, in both directions and under both spellings.
const p = new Point(3);
const asObject: object = p;
const asUnknown: unknown = p;
console.log(asObject === p, p === asObject, asUnknown === p);

const d = new Date(11);
const ud: unknown = d;
console.log(ud === d, ud !== d);

// A box compared with a value it does not hold, and one compared with a value
// under a different tag. Neither is the box's own, so both are false.
const other = new Point(4);
console.log(asObject === other, asUnknown === new Date(0));

const strU: unknown = "s";
console.log(strU === p);

// The thrown value is the caught one, which is what the box exists to keep.
const thrown = new Error("boom");
try {
  throw thrown;
} catch (caught) {
  console.log(caught === thrown);
}
