// Classes under `ProgramLifetime` are never counted or collected: a tree with
// parent links, a subclass, references from counted objects that come and go,
// a field overwritten, a table keyed by them, and the graph published to a
// worker, which has to reach the counted arrays inside it.
import type { ProgramLifetime } from "@scriptc/types";
import type * as sc from "@scriptc/types";
import { Worker } from "node:worker_threads";
import { publish } from "@scriptc/threads";
import { Node, Leaf, Tag } from "./tree.ts";

class Holder {
  held: Node | undefined;
  notes: string[] = [];
  constructor(n: Node | undefined) { this.held = n; }
}

class Interned implements sc.ProgramLifetime {
  readonly text: string;
  constructor(text: string) { this.text = text; }
}

class Local implements ProgramLifetime {
  value = 0;
}

function tree(depth: number, name: string): Node {
  const n = depth === 0 ? new Leaf(name) : new Node(name);
  if (depth > 0) {
    for (let i = 0; i < 3; i++) {
      const kid = tree(depth - 1, name + "." + i);
      kid.parent = n;
      n.kids.push(kid);
    }
  }
  return n;
}

function count(n: Node): number {
  let c = 1;
  for (const k of n.kids) c += count(k);
  return c;
}

const root = tree(5, "r");
console.log("nodes", count(root));

let holders: Holder[] = [];
for (let i = 0; i < 2000; i++) {
  const h = new Holder(root.kids[i % 3]!);
  h.notes.push("n" + i);
  holders.push(h);
}
holders = holders.slice(0, 5);
let total = 0;
for (const h of holders) if (h.held) total += h.held.name.length;
console.log("held", total, holders[4]!.notes[0]);

let leaf: Node = root;
while (leaf.kids.length > 0) leaf = leaf.kids[leaf.kids.length - 1]!;
console.log(leaf instanceof Leaf, leaf.name, leaf.parent?.name, (leaf as Leaf).weight);

root.kids[0]!.kids = [];
console.log("after cut", count(root));

const tags = new Map<Node, Tag>();
for (const k of root.kids) tags.set(k, new Tag(k.name.toUpperCase()));
tags.delete(root.kids[1]!);
console.log("tags", [...tags.values()].map((t) => t.label).join(","));

const words = ["a", "b", "a", "c", "b", "a"].map((w) => new Interned(w));
console.log("interned", words.filter((w) => w.text === "a").length);

const locals: Local[] = [];
for (let i = 0; i < 100; i++) {
  const l = new Local();
  l.value = i;
  if (i % 10 === 0) locals.push(l);
}
console.log("locals", locals.reduce((s, l) => s + l.value, 0));

const shared = publish(tree(3, "p"));
const w = new Worker(new URL("./worker.ts", import.meta.url), { workerData: shared });
w.on("message", (m) => console.log("worker", m, "main", count(shared)));
