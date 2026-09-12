// A tuple is an array to node, and this compiler read it as a layout of its
// own: refused where an array was wanted, boxed as an object inside an
// `unknown` so `Array.isArray` said no, and indexable only by a literal.
// Each of those is one line here. Where an array is wanted the positions are
// copied into one; into an `unknown` they become an array of unknowns and
// come back out position by position; a computed index tests each position
// in turn and is absent past the tuple's own length.
function pair(): number[] { return [1, 2] as [number, number]; }
async function apair(): Promise<number[]> { return await Promise.all([Promise.resolve(10), Promise.resolve(20)]); }
const t: [string, string] = ["a", "b"];
const arr: string[] = t;
console.log(pair().join(","), (await apair()).join(","), arr.length, arr[1]);
const u: unknown = t;
console.log(Array.isArray(u));
const back = u as [string, string];
console.log(back[0], back[1], back.length);
const mixed: [number, string, boolean?] = [1, "two"];
for (let i = 0; i < 4; i++) console.log(i, mixed[i] ?? "none");
const homogeneous: [string, string, string] = ["a", "b", "c"];
let total = 0;
for (let i = 0; i < homogeneous.length; i++) total += (homogeneous[i] ?? "").length;
console.log(total);
const parsed: unknown = JSON.parse("[1, 2]");
const p = parsed as [number, number];
console.log(p[0] + p[1]);

export {};
