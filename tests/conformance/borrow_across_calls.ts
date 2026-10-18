// An element read out of an array is borrowed across a call only where the
// call cannot take it out: one that pops, splices, overwrites the field the
// array lives in, or reaches either through a method or a closure keeps the
// element counted, and the element read after the call is still there.
class Item {
  v: number;
  constructor(v: number) { this.v = v; }
}
class Bag {
  items: Item[] = [];
  label = "bag";
}
function fill(b: Bag, n: number): Bag {
  for (let i = 0; i < n; i++) b.items.push(new Item(i));
  return b;
}
function look(b: Bag): number { return b.items.length; }
function pop(b: Bag): number { const x = b.items.pop(); return x ? x.v : -1; }
function cut(b: Bag): number { const gone = b.items.splice(0, 2); return gone.length; }
function reset(b: Bag): number { b.items = []; return 0; }
function rename(b: Bag): number { b.label = b.label + "!"; return 1; }

function walk(b: Bag, f: (b: Bag) => number): number {
  let s = 0;
  for (const it of b.items) s += f(b) * 1000 + it.v;
  return s;
}
function walkLook(b: Bag): number {
  let s = 0;
  for (const it of b.items) s += look(b) + it.v;
  return s;
}
function walkPop(b: Bag): number {
  let s = 0;
  for (const it of b.items) s += pop(b) + it.v;
  return s;
}
function walkCut(b: Bag): number {
  let s = 0;
  for (const it of b.items) s += cut(b) + it.v;
  return s;
}
function walkReset(b: Bag): number {
  let s = 0;
  const items = b.items;
  for (const it of items) s += reset(b) + it.v;
  return s;
}
function walkRename(b: Bag): number {
  let s = 0;
  for (const it of b.items) s += rename(b) + it.v;
  return s;
}

abstract class Op { abstract run(b: Bag): number; }
class Peek extends Op { run(b: Bag): number { return b.items.length; } }
class Drain extends Op { run(b: Bag): number { b.items.length = 0; return 7; } }
function walkOp(b: Bag, op: Op): number {
  let s = 0;
  for (const it of b.items) s += op.run(b) + it.v;
  return s;
}

console.log(walkLook(fill(new Bag(), 5)));
console.log(walkPop(fill(new Bag(), 6)));
console.log(walkCut(fill(new Bag(), 7)));
console.log(walkReset(fill(new Bag(), 4)));
console.log(walkRename(fill(new Bag(), 4)));
console.log(walk(fill(new Bag(), 5), pop), walk(fill(new Bag(), 5), look));
console.log(walkOp(fill(new Bag(), 5), new Peek()), walkOp(fill(new Bag(), 5), new Drain()));
