// An alias that expands into itself has no fixed point as a rewrite, and one
// shape it can still have: `unknown` is a set of shapes that already contains
// an array of itself and a record of itself, so an alias whose expansion holds
// exactly those shapes is a cell of the same kind.
//
// It is not `unknown` itself. `unknown` is those six shapes plus the described
// box, which takes a `Date`, and a JSON document does not; the other half of
// this pair is `examples/types/json_value_date.ts`, where `tsc` refuses the
// same line. A cycle missing one of the six is refused by name, which
// `examples/types/t_alias_recursive_union.ts` pins.

type JSONPrimitive = string | boolean | number | null;
type JSONValue = JSONPrimitive | JSONObject | JSONArray;
type JSONObject = { [key: string]: JSONValue };
type JSONArray = JSONValue[];

function describe(v: JSONValue): string {
  if (typeof v === "string") {
    return "s:" + v;
  }
  if (typeof v === "number") {
    return "n:" + v;
  }
  if (typeof v === "boolean") {
    return "b:" + v;
  }
  if (v === null) {
    return "null";
  }
  if (Array.isArray(v)) {
    return "a:" + v.length;
  }
  return "o";
}

// Every one of the six, written where the alias is what says they fit.
const doc: JSONValue = {
  name: "hono",
  tags: ["a", "b"],
  count: 2,
  ok: true,
  none: null,
};
console.log(JSON.stringify(doc));
console.log(describe("x"), describe(1), describe(true), describe(null));

// The two containers are the alias itself, so each goes where one is wanted.
const arr: JSONArray = [1, "two", null, true];
const obj: JSONObject = { k: "v", n: 3 };
console.log(describe(arr), describe(obj));
console.log(JSON.stringify(arr), JSON.stringify(obj));

// And an element read back out is the alias again, not something wider.
for (const e of arr) {
  console.log(describe(e));
}

// As deep as it was written, which is what the runtime's own walk is for.
const deep: JSONValue = [1, [2, [3, [4, null]]], { a: { b: ["c"] } }];
console.log(JSON.stringify(deep));
console.log(describe(deep));

// The alias in a position that is not its own declaration.
function count(v: JSONValue): number {
  if (Array.isArray(v)) {
    let n = 0;
    for (const e of v) {
      n = n + count(e);
    }
    return n;
  }
  return 1;
}
console.log(count(deep), count(arr), count("one"));
