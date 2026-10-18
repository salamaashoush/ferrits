// `publish` makes a graph immutable and lets it cross a worker's boundary by
// reference: the tree here is built once, published, handed to a worker in
// `workerData` and counted on both threads, and writes into it are refused on
// either. Under node the same package freezes and the message is a copy, which
// is why nothing printed depends on which of the two happened.
import { Worker } from "node:worker_threads";
import { publish } from "@scriptc/threads";
import { type Tree, build, count } from "./tree.ts";

class Box {
  label = "Salama";
  bytes: Uint8Array | undefined = undefined;
  tags: string[] = ["a"];
  meta = new Map<string, number>();
}

const p = publish(new Box());
const tries: [string, () => void][] = [
  ["field", () => { p.label = "x"; }],
  ["index", () => { p.tags[0] = "b"; }],
  ["push", () => { p.tags.push("c"); }],
  ["pop", () => { p.tags.pop(); }],
  ["map", () => { p.meta.set("k", 1); }],
];
for (const [name, f] of tries) {
  try {
    f();
    console.log(name, "wrote");
  } catch (e) {
    console.log(name, (e as Error).name, (e as Error).message);
  }
}

// A graph holding what the contract refuses is left as it was.
const bad = new Box();
bad.bytes = new Uint8Array(2);
try {
  publish(bad);
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
bad.label = "still writable";
console.log(bad.label);

const tree: Tree = publish(build(6));
const w = new Worker(new URL("./worker.ts", import.meta.url), { workerData: { tree } });
w.on("message", (m: { n: number; root: string; leaf: string; refused: string }) => {
  console.log("worker", m.n, m.root, m.leaf, m.refused);
  console.log("main", count(tree));
  void w.terminate();
});
