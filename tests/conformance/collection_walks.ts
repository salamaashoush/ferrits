// A `Map` or a `Set` is walked in place rather than through a snapshot, so an
// entry added during the walk is visited and one deleted before its turn is
// not, which is what node does. The walk holds a position rather than a
// pointer, so a `set` that grows the table mid-walk is safe, and it is closed
// on every way out: the end, `break`, `return` and a throw. The bindings hold
// the doubles the table holds, which is what `Set<number>` with `0.5` in it
// once got wrong, binding an integer and printing `0`.
class P { x: number; constructor(x: number) { this.x = x; } }

function addDuring() {
  const m = new Map<number, string>([[1, "a"], [2, "b"]]);
  const seen: number[] = [];
  for (const [k, v] of m) {
    seen.push(k);
    if (k < 4) m.set(k + 2, v + "!");
  }
  console.log("add", seen, m.size, [...m.values()]);
}

function deleteDuring() {
  const s = new Set<string>(["a", "b", "c", "d"]);
  const seen: string[] = [];
  for (const x of s) {
    seen.push(x);
    if (x === "a") s.delete("c");
    if (x === "b") { s.delete("b"); s.add("e"); }
  }
  console.log("delete", seen, [...s]);
}

function clearDuring() {
  const m = new Map<string, number>([["a", 1], ["b", 2], ["c", 3]]);
  const seen: string[] = [];
  for (const [k, v] of m) {
    seen.push(k + v);
    if (k === "b") { m.clear(); m.set("z", 26); }
  }
  console.log("clear", seen, [...m.entries()]);
}

function exits(): number {
  const m = new Map<string, number>([["a", 1], ["b", 2], ["c", 3], ["d", 4]]);
  let acc = 0;
  outer: for (let i = 0; i < 3; i++) {
    for (const [k, v] of m) {
      if (v === 2) continue;
      if (v === 4 && i === 1) break outer;
      if (v === 3 && i === 2) return acc;
      acc += v;
    }
  }
  return acc + 1000;
}

function throws() {
  const m = new Map<string, number>([["a", 1], ["b", 2]]);
  try {
    for (const [k, v] of m) {
      if (v === 2) throw new Error("stop at " + k);
    }
  } catch (e) {
    if (e instanceof Error) console.log("caught", e.message);
  }
  m.delete("a");
  m.set("c", 3);
  m.set("d", 4);
  for (let i = 0; i < 20; i++) m.set("k" + i, i);
  for (let i = 0; i < 20; i++) m.delete("k" + i);
  console.log("after throw", [...m.keys()]);
}

function* gen(m: Map<string, number>): Generator<string> {
  for (const [k, v] of m) {
    yield k + v;
    if (v === 1) m.set("q", 9);
  }
}

function keyKinds() {
  const b = new Map<boolean, string>([[true, "t"], [false, "f"]]);
  for (const [k, v] of b) console.log("bool", k, v, typeof k);
  const o = new Map<P, number>();
  const p1 = new P(1), p2 = new P(2);
  o.set(p1, 10); o.set(p2, 20);
  for (const [k, v] of o) console.log("obj", k.x, v);
  for (const k of o.keys()) console.log("objkey", k.x);
  const u = new Map<number | string, boolean>([[1, true], ["one", false]]);
  for (const [k, v] of u) console.log("sum", k, typeof k, v);
  const opt = new Map<number | undefined, string>([[undefined, "u"], [3, "three"]]);
  for (const [k, v] of opt) console.log("opt", k, v);
  const nested = new Map<string, number[]>([["a", [1, 2]], ["b", [3]]]);
  for (const [k, v] of nested) console.log("arr", k, v.length, v[0]);
  const strs = new Map<string, string>([["x", "y"]]);
  for (const [k, v] of strs) console.log("str", k + v);
  const ss = new Set<P>([p1, p2]);
  for (const p of ss) console.log("setobj", p.x);
  for (const [a, b2] of ss.entries()) console.log("setentries", a.x, b2.x);
  for (const [k] of strs) console.log("k only", k);
  for (const [, v] of strs) console.log("v only", v);
  for (const e of strs) console.log("pair", e, e[0], e.length);
  for (const e of strs.entries()) console.log("pair2", e);
}

function captured() {
  const m = new Map<string, number>([["a", 1], ["b", 2]]);
  const f = () => m.size;
  let total = 0;
  for (const [k, v] of m) total += v + f() + k.length;
  console.log("captured", total);
}

function holdsAfter() {
  const m = new Map<string, P>([["a", new P(1)], ["b", new P(2)]]);
  let last: P | undefined;
  const all: P[] = [];
  for (const [k, v] of m) { last = v; all.push(v); }
  m.clear();
  console.log("held", last?.x, all.map((p) => p.x));
  const strs = new Map<number, string>([[1, "one"], [2, "two"]]);
  const keep: string[] = [];
  for (const v of strs.values()) { keep.push(v); strs.delete(1); }
  console.log("kept", keep, strs.size);
}

function nestedSame() {
  const s = new Set<number>([1, 2, 3]);
  const pairs: string[] = [];
  for (const a of s) for (const b of s) if (a < b) pairs.push(a + "-" + b);
  console.log("nested", pairs);
  s.add(4);
  console.log("grow after nested", [...s]);
}

function forEachMut() {
  const m = new Map<string, number>([["a", 1], ["b", 2]]);
  const seen: string[] = [];
  m.forEach((v, k) => {
    seen.push(k + v);
    if (k === "a") { m.set("c", 3); m.delete("b"); }
  });
  console.log("forEach", seen, m.size);
  const s = new Set<number>([1, 2]);
  s.forEach((v, v2) => { if (v === 1) s.add(3); console.log("set forEach", v, v2); });
}

function empty() {
  const m = new Map<string, number>();
  let n = 0;
  for (const [k, v] of m) n += v + k.length;
  for (const v of m.values()) n += v;
  for (const k of m.keys()) n += k.length;
  console.log("empty", n);
}

addDuring();
deleteDuring();
clearDuring();
console.log("exits", exits());
throws();
const gm = new Map<string, number>([["a", 1], ["b", 2]]);
console.log("gen", [...gen(gm)]);
keyKinds();
captured();
holdsAfter();
nestedSame();
forEachMut();
empty();

const fm = new Map<string, number>([["a", 1.5], ["b", 2]]);
fm.forEach((v, k) => console.log(k, v, v / 2));
const fs = new Set<number>([0.5, 1, 2.25]);
fs.forEach((v) => console.log(v, v * 2));
for (const x of fs) console.log(x, x + 0.5);
for (const v of fm.values()) console.log(v);
const ints = [1, 2, 3];
let sum = 0;
for (const x of fs) { ints.push(x); sum += x; }
console.log(ints, sum);

// A view kept rather than walked is a cursor over the same entries: what is
// added after it was made is reached, what is deleted before its turn is
// not, a chain that stops early leaves the cursor where it stopped, and one
// that has run out stays done when the table grows.
const cm = new Map<string, number>([["a", 1.5], ["b", 2], ["c", 3]]);
const cit = cm.entries();
console.log(cit.next());
cm.set("d", 4);
cm.delete("b");
console.log([...cit]);
cm.set("e", 5);
console.log(cit.next());
const cks = cm.keys();
console.log(cks.take(2).toArray(), cks.next(), [...cks]);
console.log(cm.values().map((v) => v * 2).filter((v) => v > 4).toArray());
const cs = new Set<string>(["x", "y", "z"]);
const csi = cs.values();
console.log(csi.next().value, [...cs.entries()], Array.from(csi));
const held = new Map<number, { n: number }>([[1, { n: 1 }], [2, { n: 2 }]]);
const hi = held.values();
const firstHeld = hi.next().value;
held.clear();
console.log(firstHeld?.n, hi.next().done);
const rec: Record<string, number> = {};
for (let i = 0; i < 10; i++) rec["n" + (i % 3)] = (rec["n" + (i % 3)] ?? 0) + 1;
let recSum = 0;
for (const [k, v] of Object.entries(rec)) recSum += v + k.length;
console.log(recSum, Object.entries(rec), [...cm], ints);
