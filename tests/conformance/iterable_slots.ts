// An array, a `Set`, a `Map` or a string where an `Iterable<T>` or an
// `Iterator<T>` is declared walks the value's own cursor, live; a builtin's
// `[Symbol.iterator]()` is that cursor, which has no `return` or `throw`;
// and an iterable bound or `Symbol.asyncIterator in s` is settled per type.
function nums(): Iterable<number> { return [1, 2, 3]; }
function halves(): Iterable<number> { return [0.5, 1.5]; }
function flags(): Iterable<boolean> { return [true, false, true]; }
function words(): Iterable<string> { return new Set(["a", "b"]); }
function pairs(): Iterable<[string, number]> { return new Map([["x", 1], ["y", 2]]); }
class P { n: number; constructor(n: number) { this.n = n; } }
function objs(): Iterable<P> { return [new P(7), new P(8)]; }
console.log([...nums()].join(","), [...halves()].join(","), [...flags()].join(","), [...words()].join(","));
for (const [k, v] of pairs()) console.log(k, v);
for (const p of objs()) console.log(p.n);
const live = [1, 2];
const it: Iterator<number> = live[Symbol.iterator]();
live.push(3);
let r = it.next();
while (!r.done) { console.log("live", r.value); r = it.next(); }
const s = new Set([10, 20]);
const si: Iterator<number> = s[Symbol.iterator]();
console.log(si.next().value, si.next().value, si.next().done);
function firstOf<T>(xs: Iterable<T>): T | undefined { for (const x of xs) return x; return undefined; }
console.log(firstOf([1, 2]), firstOf(new Set(["a"])), firstOf("xy"));
function nums2(): Iterable<number> { return [1, 2]; }
console.log([...nums2()].join(","));
function pull<T>(source: Iterable<T>): T[] {
  const it: Iterator<T> = source[Symbol.iterator]();
  const out: T[] = [];
  for (;;) {
    const r = it.next();
    if (r.done) break;
    out.push(r.value);
  }
  if (typeof it.return === "function") it.return();
  return out;
}
function* gen3(): Generator<number> { yield 1; yield 2; }
class Bag implements Iterable<string> {
  *[Symbol.iterator](): Iterator<string> { yield "a"; yield "b"; }
}
console.log(pull([1, 2, 3]).join(","), pull(new Set(["x", "y"])).join(","), pull(gen3()).join(","), pull(new Bag()).join(","), pull("hi").join(","));
async function pullAsync<T>(source: AsyncIterable<T>): Promise<T[]> {
  const it: AsyncIterator<T> = source[Symbol.asyncIterator]();
  const out: T[] = [];
  for (;;) {
    const r = await it.next();
    if (r.done) break;
    out.push(r.value);
  }
  return out;
}
async function* agen3(): AsyncGenerator<number> { yield 5; yield 6; }
pullAsync(agen3()).then((v) => console.log(v.join(",")));
function* g4(): Generator<number> { yield 1; }
async function* ag4(): AsyncGenerator<number> { yield 1; }

const gi = g4();
const at = ag4();
console.log(typeof gi.return, typeof gi.throw, typeof at.return, typeof at.next);
const s2 = new Set([1]);
const si2: Iterator<number> = s2[Symbol.iterator]();
console.log(typeof si2.return, si2.next().value);

function kind<S extends Iterable<unknown> | AsyncIterable<unknown>>(s: S): string {
  return Symbol.asyncIterator in s ? "async" : "sync";
}
async function* ag5(): AsyncGenerator<number> { yield 1; }
function* g5(): Generator<number> { yield 1; }
console.log(kind([1]), kind(g5()), kind(ag5()), kind(new Set([1])));
