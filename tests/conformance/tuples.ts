const m = new Map<string, number>();
m.set("a", 1); m.set("b", 2); m.set("c", 3);

for (const [k, v] of m) { console.log(k, "->", v); }
for (const [k, v] of m.entries()) { console.log("entry", k, v); }

const pair: [string, number] = ["x", 9];
console.log(pair[0], pair[1], pair.length);
const [name, count] = pair;
console.log(name, count);

const pairs: [string, number][] = [["a", 1], ["b", 2]];
let total = 0;
for (const [, n] of pairs) { total = total + n; }
console.log("total:", total);

const scores = { alice: 3, bob: 5 };
for (const [who, s] of Object.entries(scores)) { console.log(who, s); }

function swap([a, b]: [number, string]): [string, number] { return [b, a]; }
const sw = swap([7, "z"]);
console.log(sw[0], sw[1]);
