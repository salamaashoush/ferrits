// `as const` reaches every literal inside an array, so a list of pairs is a
// tuple of tuples, and a walk over tuples of one shape whose positions differ
// only as literals binds each name to the union of what that position holds.
const low = [1, 2];
const high = [30];
for (const [name, list] of [["low", low], ["high", high]] as const) {
  console.log(name, list.length, list[0]);
}
const pairs = [["x", 1], ["y", 2]] as const;
const first: "x" = pairs[0][0];
console.log(first, pairs[1][1], pairs.length);
