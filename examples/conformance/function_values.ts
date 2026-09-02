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
