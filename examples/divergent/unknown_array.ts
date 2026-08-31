// irreconcilable: no flag reproduces the JavaScript answer here.
//
// An `unknown` holds an array under one tag whatever its elements are. That is
// what lets a `string[]` cross into one for the cost of an `or`, and it is why
// the array that comes back is the array that went in rather than a copy of
// it.
//
// What the tag does not carry is what the slots hold. A `string[]`'s are
// `TsString *` and an `unknown`'s are words with a tag in the low three bits,
// so reading one as the other answers whatever those bits happen to be. Every
// reading of the payload therefore asks the container first, which is one
// question in three places: the narrowing, the printer and `JSON.stringify`.
// An array that reached the `unknown` from a typed value stops the program at
// each of them.
//
// Node reads it and prints the elements. The two ways to agree are a copy,
// which loses the identity the widening exists to keep, and an element read
// that dispatches on the container rather than loading from it, which would
// put a call where every `unknown[]` read is a load today. `ROADMAP.md` has
// the second under "Next".
const words: string[] = ["alpha", "beta"];
const u: unknown = words;

// Everything the tag alone can answer agrees with node.
console.log(Array.isArray(u), typeof u, u === words, u === undefined);

if (Array.isArray(u)) {
  console.log(u[0]);
}
