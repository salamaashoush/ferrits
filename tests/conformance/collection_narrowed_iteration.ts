// A `Map` or a `Set` narrowed out of an `unknown` by `instanceof` reads as
// `Map<any, any>`, and the table itself holds whatever it was made with: string
// keys, doubles, booleans, objects. Walking it, spreading it, its three views,
// `forEach` and `Object.fromEntries` each box the entry by what the table
// holds, since the type said nothing. Read as `unknown`s outright, a string
// key printed as `null` and a number key was a crash.

const a: unknown = new Set(["x", "y"]);
const b: unknown = new Set([1, 2]);
for (const s of [a, b]) {
  if (s instanceof Set) console.log(s.size, [...s], Array.from(s.values()), [...s.keys()]);
}
const m: unknown = new Map<string, number>([["k", 1], ["j", 2]]);
const n: unknown = new Map<number, string>([[7, "seven"]]);
const o: unknown = new Map<boolean, string>([[true, "t"], [false, ""]]);
for (const x of [m, n, o]) {
  if (x instanceof Map) {
    console.log(x.size, [...x.keys()], [...x.values()], [...x.entries()], [...x]);
    for (const [k, v] of x) console.log(typeof k, k, v);
    for (const k of x.keys()) console.log("key", k);
    x.forEach((v, k) => console.log("each", k, v));
    console.log(Object.fromEntries(x));
  }
}
class Pt { v: number; constructor(v: number) { this.v = v; } }
const p: unknown = new Map<Pt, number>([[new Pt(1), 2]]);
if (p instanceof Map) for (const [k, v] of p) console.log(k instanceof Pt, v, (k as Pt).v);
const seen: unknown = new Set<unknown>(["s", 5, null, [1]]);
if (seen instanceof Set) console.log([...seen]);

const flags: unknown = new Map<string, boolean>([["a", true], ["b", false]]);
if (flags instanceof Map) console.log([...flags.values()], flags.get("a"), [...flags.keys()]);
const bits: unknown = new Set<boolean>([true, false]);
if (bits instanceof Set) console.log([...bits], bits.has(true));
const one: unknown = true;
console.log(one, typeof one);
