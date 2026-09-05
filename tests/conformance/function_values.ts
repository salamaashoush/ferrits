// A function that is not called where it is named.
//
// Three shapes, and the first two used to be one refusal each: an element of an
// array of functions called by index, a function read out of a record, and a
// method with its receiver. What makes the last one worth spelling out is that
// JavaScript's `c.m` carries no receiver at all, so this file writes `bind`
// rather than the bare method, and reading one is a compile error here.

type Handler = (x: number) => string;

const arr: Handler[] = [(x) => `a${x}`, (x) => `b${x * 2}`];
console.log(arr[0]!(1), arr[1]!(3));
for (let i = 0; i < arr.length; i++) {
  console.log(arr[i]!(i));
}
for (const h of arr) {
  console.log(h(9));
}

const table: Record<string, Handler> = {
  double: (x) => `${x * 2}`,
  negate: (x) => `${-x}`,
};
console.log(table["double"]!(4), table["negate"]!(4));

// A function answered by a call, called straight away.
function pick(i: number): Handler {
  return arr[i]!;
}
console.log(pick(1)(5));

const nested: Handler[][] = [arr];
console.log(nested[0]![1]!(2));

const bag = { go: (x: number) => x + 100 };
console.log(bag.go(1));

// A method with its receiver. The closure keeps the object alive, and the call
// through it dispatches exactly as the written call would.
abstract class Entity {
  id: number;
  constructor(id: number) { this.id = id; }
  abstract step(dt: number): number;
  bound(): (dt: number) => number { return this.step.bind(this); }
}
class Mover extends Entity {
  v: number = 1.5;
  step(dt: number): number { return this.id + this.v * dt; }
}
class Still extends Entity {
  step(dt: number): number { return this.id; }
}
const entities: Entity[] = [new Mover(1), new Still(2), new Mover(3)];
const steps: ((dt: number) => number)[] = entities.map((e) => e.step.bind(e));
let total = 0;
for (const f of steps) {
  total += f(2);
}
console.log(total);
console.log(entities[0]!.bound()(4), entities[1]!.bound()(4));

class Greet {
  who: string;
  constructor(who: string) { this.who = who; }
  hi(x: string): string { return `${x}, ${this.who}`; }
  quiet(): void { console.log("quiet " + this.who); }
}
const g = new Greet("world");
const hi = g.hi.bind(g);
console.log(hi("hello"));
const quiet = g.quiet.bind(g);
quiet();
// A second `bind` of one method is the same thunk over a second environment.
const also = g.hi.bind(new Greet("other"));
console.log(also("hey"), hi("still"));

// A named function read as a value, in a scope where a lambda also captured
// something. The two closures are over different environments, and the one
// that captured nothing must not be released with the other's layout.
function twice(x: number): string { return `${x * 2}`; }
function scoped(): string {
  const prefix = "<";
  const suffix = ">";
  const wrap: Handler = (x) => `${prefix}${x}${suffix}`;
  const plain: Handler = twice;
  const both: Handler[] = [wrap, plain];
  return both[0]!(1) + both[1]!(2);
}
console.log(scoped(), scoped());

// A rest parameter on a function that is not a `function`.
//
// The parameter list carries it as a field of its own rather than as the last
// of the items, so a walk over those alone never bound it: an arrow's `rest`
// read against nothing at all and answered the `number` an unknown symbol
// gives, where the same parameters on a `function` had always worked. Once the
// name was bound the call site still had to pack, and until it did
// `join("-", "a", "b")` handed the closure a string where the array goes and
// `ts_array_join` walked its length word. The two-argument case printed a
// plausible answer, which is the half worth remembering.
const join = (sep: string, ...parts: string[]): string => parts.join(sep);
console.log(join("-"), join("-", "a"), join("-", "a", "b", "c"));

// Written as a type, where a rest is not a parameter taking an array: the
// minimum is the fixed ones and the call packs the remainder.
const addAll: (...ns: number[]) => number = (...ns) => {
  let t = 0;
  for (const n of ns) {
    t = t + n;
  }
  return t;
};
console.log(addAll(), addAll(1), addAll(1, 2, 3));

// And through a slot, where the callee is an expression rather than a name.
const ops: Record<string, (...ns: number[]) => number> = { addAll };
console.log(ops["addAll"]!(4, 5));

function applyTwo(f: (...ns: number[]) => number, a: number, b: number): number {
  return f(a, b);
}
console.log(applyTwo(addAll, 7, 8));

// A rest that collects nothing still arrives as an array.
const howMany = (first: string, ...others: string[]): number => others.length;
console.log(howMany("x"), howMany("x", "y", "z"));

// An interface of more than one call signature, which is an overload set.
//
// A closure is one value with one entry, so the type is the widest of the
// signatures: per position the union of the parameters, the arity the longest,
// the minimum the shortest. Every call any signature accepts fits that, which
// is what makes one entry possible, and the body sees the union and narrows.
//
// What the widest does not say is which calls those are, so the set is checked
// first, in declaration order and first match wins, which is `tsc`'s rule.
// `examples/types/overload_no_signature.ts` is the call that fits the widest
// and matches no signature, which `tsc` refuses too.
interface SetHeader {
  (name: "Content-Type", value?: string, opts?: { append?: boolean }): string;
  (name: string, value?: string, opts?: { append?: boolean }): string;
}

const setHeader: SetHeader = (name, value, opts): string =>
  `${name}=${value ?? "-"}${opts === undefined ? "" : "!"}`;

console.log(setHeader("Content-Type", "text/html"));
console.log(setHeader("X-Other"), setHeader("X-Other", "v", { append: true }));

// The signatures disagreeing about what a parameter is, which is where the
// union in the entry comes from and where the body has to narrow.
interface MakeBody {
  (data: string, status?: number): string;
  (data: string, init?: { code: number }): string;
}

const makeBody: MakeBody = (data, second): string => {
  if (typeof second === "number") {
    return `${data}/${second}`;
  }
  return `${data}/${second === undefined ? "-" : second.code}`;
};

console.log(makeBody("a", 204), makeBody("b", { code: 7 }), makeBody("c"));
