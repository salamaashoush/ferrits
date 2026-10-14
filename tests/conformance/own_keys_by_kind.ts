// The own properties of a value that is not a layout, where a walk asks.
//
// An array's are its indices as strings, which is what `for...in` over one
// steps and what `Object.keys` answers for an array an `unknown` turned out
// to hold. A walk over whatever an `unknown` may hold has an arm for every
// kind, and each lists what node lists for it.
const xs = ["a", "b", "c"];
for (const k in xs) console.log(k, xs[Number(k)]);
function keysOf(v: unknown): string {
  try {
    return typeof v === "object" ? Object.keys(v as object).join(",") : "not an object";
  } catch (error) {
    return (error as Error).name + ": " + (error as Error).message;
  }
}
console.log(keysOf(xs), "|", keysOf({ a: 1, b: 2 }), "|", keysOf(3));
export {};
