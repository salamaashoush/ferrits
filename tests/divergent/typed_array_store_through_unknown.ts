// irreconcilable: a value an array of strings cannot hold, pushed through a name that takes any, stops the program.
//
// The array is the one that went into the `unknown`, slots and all, and a
// slot of a `string[]` holds a string and nothing else. node stores the
// number and the array holds two kinds from then on; here the push throws a
// `TypeError` naming the mismatch rather than write a slot its own readers
// would misread.
const words: string[] = ["alpha"];
const u: unknown = words;
if (Array.isArray(u)) {
  try {
    u.push(3);
  } catch (e) {
    console.log("stopped", (e as Error).name);
  }
}
console.log(words);
export {};
