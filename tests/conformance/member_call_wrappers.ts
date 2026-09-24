// A method called through what the types erase keeps its receiver:
// `(o.m)(x)`, `(o.m as F)(x)`, `(o.m satisfies F)(x)` and `o.m!(x)` are each
// `o.m(x)` once the types are gone, and each was refused as a method torn off
// its object. A cast may say the member takes more than it declares, and
// the extra argument is evaluated and handed to nothing.
//
// `!` and `as` also say a function is there. Where it is not, node throws off
// the call and names what was called, rather than off a read.

class Counter {
  n = 1;
  add(k: number): number {
    this.n += k;
    return this.n;
  }
  get(): number {
    return this.n;
  }
}

const c = new Counter();
console.log((c.add)(2));
console.log(c.add!(3));
console.log((c.add as (k: number) => number)(4));
console.log((c.add satisfies (k: number) => number)(5));
console.log(((c.add))(6));
console.log((c.get as () => number)(), c.get!());
let evaluated = 0;
console.log((c.get as (x?: number) => number)(++evaluated), evaluated);
console.log((c.add as (k: number, extra?: string) => number)(2, "x"));
console.log(c["add"]!(3), (c["get"] as () => number)());
const arr = [1, 2, 3];
console.log((arr.push as (x: number) => number)(4), arr.length, arr.push!(5));

interface Maybe {
  hit?(k: number): number;
  miss?: (k: number) => number;
}

const full: Maybe = { hit: (k: number) => k * 2, miss: (k: number) => k + 1 };
console.log(full.hit!(21), full.miss!(21), (full.hit as (k: number) => number)(4), (full.miss as (k: number) => number)(4));

const empty: Maybe = {};
for (const call of [
  () => empty.hit!(1),
  () => empty.miss!(1),
  () => (empty.hit as (k: number) => number)(1),
  () => (empty.miss as (k: number) => number)(1),
]) {
  try {
    console.log(call());
  } catch (e) {
    console.log((e as Error).name, (e as Error).message);
  }
}

const f = undefined as ((k: number) => number) | undefined;
try {
  console.log(f!(1));
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
console.log(empty.hit?.(3));

export {};
