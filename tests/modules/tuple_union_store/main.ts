// A store at a position of a union of tuples goes into whichever member the
// value is, at the type that member holds there. Hono's prepared router keeps
// its routes this way.
type Indexes = Record<string, number>;
type Entry = [(number | string)[], Indexes] | [(number | string)[]];
const relocate: Record<string, Entry[]> = {};
relocate.salama = [[[], { a: 1 }]];
relocate.ashoush = [[[]]];
relocate.salama[0][1] = { ...relocate.salama[0][1], b: 2 };
relocate.salama[0][0].push(3);
relocate.ashoush[0][0].push("s");
relocate.ashoush[0][0] = [7, "t"];
console.log(JSON.stringify(relocate), relocate.salama[0][1], relocate.ashoush[0][1]);

// `[]` is every member's array, each built with its own element.
type Result = [[string, Indexes][], string[]] | [[string, Record<string, string>][]];
const results: Record<string, Result> = {
  p: [[["h", { a: 1 }]], ["q"]],
  q: [[["h", { a: "z" }]]],
};
for (const k in results) results[k][0] = [];
console.log(results.p[0].length, results.q[0].length, results.p[1]);
console.log(JSON.stringify(results));

try {
  results.missing[0] = [];
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
