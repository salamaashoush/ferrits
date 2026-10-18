import { parentPort, workerData } from "node:worker_threads";
import { publish } from "@scriptc/threads";
import { type Tree, count } from "./tree.ts";

// A receiver publishes what it receives, which is a no-op where the graph
// arrived by reference and freezes the copy where it did not.
const { tree } = workerData as { tree: Tree };
const mine = publish(tree);
// Which class the message names is the one thing the two implementations
// disagree on, node's copy having no prototype, so only the error is printed.
let refused = "";
try {
  mine.parent = mine;
} catch (e) {
  refused = (e as Error).name;
}
parentPort!.postMessage({ n: count(mine), root: mine.name, leaf: mine.kids[0]!.kids[0]!.parent!.name, refused });
