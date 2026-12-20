// Joint Iteration, which is ES2027 and which node 26.8.1 does not have.
//
// engine-lacks: node Iterator.zip
// tsc-diverges: TS2339
//
// V8 has not shipped it, so the comparison here is against bun 1.4.0 alone,
// and tsc 7.0.2 has it in no library it ships. `Math.sumPrecise` is in the
// same position and for the same reason: a finished proposal reaches the
// engines before it reaches the type definitions. That is why this is a file
// of its own rather than lines in `es2027.ts`, the skip being per file.
//
// One step is one value taken from each source at the same index, so what
// comes out is a position per source: a tuple for `zip` and a record of the
// same keys for `zipKeyed`. Neither is something a table line can say, a line
// declaring one parameter type and one result, so both are read off the
// argument as it is written. TypeScript does not infer a tuple from
// `[numbers, strings]` either; it gets one because its signature asks for it,
// and asking is what the arm in `crates/ferrits/src/infer/call.rs` does instead.

const counts = [1, 2, 3, 4];
const names = ["one", "two", "three"];
const flags = [true, false, true, false, true];

// The walk stops at the shortest source, which is the specification's default.
for (const [n, name, on] of Iterator.zip([counts, names, flags])) {
  console.log("step ", n, name, on);
}

// The same by name, which is the shape a program writes where the positions
// would otherwise have to be remembered.
for (const step of Iterator.zipKeyed({ count: counts, name: names })) {
  console.log("keyed", step.count, step.name);
}

// It answers an iterator, so the helpers are behind it.
const pairs = Iterator.zip([counts, names]).toArray();
const first = pairs[0];
console.log("length", pairs.length);
// The parts rather than the pair: bun's own inspector quotes a string with
// `"` where node uses `'`, and node cannot run this file at all, so printing
// the tuple would leave nothing to compare against.
console.log("first ", first === undefined ? "none" : first[0], first === undefined ? "" : first[1]);

// Two sources of one type is still a tuple of two positions rather than an
// array of them: it is the argument's shape that decides, not the elements'.
for (const [a, b] of Iterator.zip([counts, [10, 20]])) {
  console.log("pair ", a + b);
}

// An iterator is a source too, and so is a `Set`.
const seen = new Set<string>(["x", "y"]);
for (const [name, mark] of Iterator.zip([names, seen])) {
  console.log("mixed", name, mark);
}

// Nothing to walk where one source is empty.
const nothing: number[] = [];
console.log("empty ", Iterator.zip([counts, nothing]).toArray().length);
