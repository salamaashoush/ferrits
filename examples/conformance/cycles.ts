// A group of objects that keep each other alive and nothing else can reach.
//
// Counting alone never frees one, which is why Perceus is sound in Koka and
// not here: Koka's data cannot be cyclic and TypeScript's can. A parent
// pointer, a doubly-linked list and a registry that points back are all
// ordinary, and every one of them used to be a leak that grew without bound.
//
// What the printed lines hold is that the values are still there to read.
// What actually checks the collector is the gates around this file: the leak
// checker under `just sanitize` reports every cycle that was not collected,
// and `--rc-check` traps on a count that went wrong on the way.

class Node2 {
  name: string;
  peer: Node2 | null = null;
  kids: Node2[] = [];
  constructor(name: string) { this.name = name; }
}

// A pair that points at each other, made and dropped many times over.
function pair(i: number): void {
  const a = new Node2("a" + i);
  const b = new Node2("b" + i);
  a.peer = b;
  b.peer = a;
}
for (let i = 0; i < 20000; i++) pair(i);

// A parent holding its children in an array, each of them pointing back. The
// cycle runs through the array, which is why the collector walks one.
function tree(i: number): void {
  const root = new Node2("r" + i);
  for (let k = 0; k < 3; k++) {
    const kid = new Node2("k" + k);
    kid.peer = root;
    root.kids.push(kid);
  }
}
for (let i = 0; i < 10000; i++) tree(i);

// A ring, so the group is larger than the pair the trial decrement is easiest
// on, and a self-loop, which is the smallest one there is.
function ring(n: number): void {
  const first = new Node2("f");
  let cur = first;
  for (let i = 1; i < n; i++) {
    const next = new Node2("n" + i);
    cur.peer = next;
    cur = next;
  }
  cur.peer = first;
}
for (let i = 0; i < 500; i++) ring(32);
for (let i = 0; i < 20000; i++) {
  const s = new Node2("self");
  s.peer = s;
}

// A cycle that is still reachable, which must survive every collection. It is
// what says the trial decrement puts back what it took.
const kept = new Node2("kept");
const other = new Node2("other");
kept.peer = other;
other.peer = kept;
for (let i = 0; i < 20000; i++) pair(i);
console.log(kept.peer!.name, other.peer!.name, kept.kids.length);

// A cycle holding something the walk cannot follow. The string has to go back
// with the objects rather than being taken as part of the group or left
// behind, which is the difference between the traversal and the release.
class Holder {
  label: string;
  next: Holder | null = null;
  constructor(label: string) { this.label = label; }
}
function held(i: number): string {
  const x = new Holder("x" + i);
  const y = new Holder("y" + i);
  x.next = y;
  y.next = x;
  return x.label;
}
let last = "";
for (let i = 0; i < 20000; i++) last = held(i);
console.log(last);

// A cycle whose members are reached through a base-class field, so what the
// walk follows is decided by what was constructed rather than by the type.
class Base {
  tag: string;
  link: Base | null = null;
  constructor(tag: string) { this.tag = tag; }
}
class Derived extends Base {
  extra: number = 1;
}
for (let i = 0; i < 20000; i++) {
  const p = new Derived("d" + i);
  const q = new Base("b" + i);
  p.link = q;
  q.link = p;
}
const alive = new Derived("alive");
alive.link = alive;
console.log(alive.link.tag, alive.extra);

// A cycle that runs through a closure, which is the shape every listener that
// captures its own emitter makes. The array holds the closure, the closure
// holds the environment it captured, and the environment holds the object the
// array belongs to.
class Emitter {
  handlers: (() => number)[] = [];
  count: number = 0;
}
function registered(i: number): number {
  const e = new Emitter();
  e.handlers.push(() => { e.count += i; return e.count; });
  let sum = 0;
  for (const h of e.handlers) sum += h();
  return sum;
}
let fired = 0;
for (let i = 0; i < 20000; i++) fired += registered(1);
console.log(fired);

// The same through a field rather than an array, and with a second object in
// the group so the walk has somewhere to go before it comes back.
class Cell2 {
  run: () => number = () => 0;
  peer: Cell2 | null = null;
  hits: number = 0;
}
for (let i = 0; i < 20000; i++) {
  const a = new Cell2();
  const b = new Cell2();
  a.peer = b;
  b.peer = a;
  a.run = () => { b.hits += 1; return b.hits; };
  b.run = () => { a.hits += 1; return a.hits; };
  a.run();
  b.run();
}

// One that stays reachable while collections are running, so the trial
// decrement has to put back what it took from a closure exactly as it does
// for a field. It is inside a function because a module-level binding is
// never released, and a group nothing lets go of is not a group the collector
// was ever going to take.
function survives(): void {
  const live = new Emitter();
  live.handlers.push(() => { live.count += 7; return live.count; });
  for (const h of live.handlers) h();
  for (let i = 0; i < 20000; i++) registered(2);
  console.log(live.count, live.handlers.length);
}
survives();
