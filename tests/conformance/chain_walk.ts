// Walks up a chain of `parent` fields, which the counting pass borrows from
// the node the walk began at while nothing can write a field. Each shape here
// is one the borrow has to give up or pay for: a write to the field mid-walk,
// the found node returned, thrown, or kept in an array past the walk.
class Node {
  parent: Node | undefined = undefined;
  kind = 0;
  name: string;
  constructor(name: string) {
    this.name = name;
  }
}

function rootOf(node: Node): Node {
  let parent = node.parent;
  if (parent === undefined) return node;
  for (;;) {
    const next: Node | undefined = parent.parent;
    if (next === undefined) return parent;
    parent = next;
  }
}

function depth(start: Node): number {
  let d = 0;
  for (let n: Node | undefined = start; n !== undefined && n.kind !== 7; n = n.parent) d++;
  return d;
}

function relink(start: Node, to: Node): number {
  let d = 0;
  for (let n: Node | undefined = start; n !== undefined; n = n.parent) {
    d++;
    if (d === 3) n.parent = to;
  }
  return d;
}

function throwRoot(start: Node): never {
  let n = start;
  while (n.parent !== undefined) n = n.parent;
  throw n;
}

function collect(start: Node): Node[] {
  const out: Node[] = [];
  for (let n: Node | undefined = start; n !== undefined; n = n.parent) out.push(n);
  return out;
}

const nodes: Node[] = [];
let prev: Node | undefined = undefined;
for (let i = 0; i < 20; i++) {
  const n = new Node("n" + i);
  n.parent = prev;
  nodes.push(n);
  prev = n;
}
let total = 0;
for (let i = 0; i < 200; i++) total += depth(nodes[19]!) + rootOf(nodes[i % 20]!).name.length;
console.log("walked", total);
const kept = collect(nodes[19]!);
const other = new Node("other");
console.log("relinked after", relink(nodes[19]!, other), "now", depth(nodes[19]!), rootOf(nodes[19]!).name);
nodes.length = 0;
prev = undefined;
console.log("kept", kept.length, kept[kept.length - 1]!.name, kept[0]!.parent!.name);
try {
  throwRoot(kept[5]!);
} catch (e) {
  console.log("thrown", (e as Node).name);
}
