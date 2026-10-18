// A published tree whose base class has more subclasses than its publish walk
// names one by one: each node's own walk is reached through its vtable, and
// the worker counts every node of the graph it was handed by reference.
import { Worker } from "node:worker_threads";
import { publish } from "@scriptc/threads";
import { A, B, C, D, E, type Node } from "./tree.ts";
function build(depth: number): Node {
  const k = depth % 5;
  const n = k === 0 ? new A(depth) : k === 1 ? new B(depth) : k === 2 ? new C(depth) : k === 3 ? new D(depth) : new E(depth);
  if (depth > 0) for (let i = 0; i < 3; i++) n.kids.push(build(depth - 1));
  return n;
}
const root = publish(build(7));
const w = new Worker(new URL("./worker.ts", import.meta.url), { workerData: root });
w.on("message", (m) => console.log("main", root.kids.length, root.describe(), root.count(), "worker", m));
