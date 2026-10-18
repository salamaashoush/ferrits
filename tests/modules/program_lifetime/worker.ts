import { parentPort, workerData } from "node:worker_threads";
import type { Node } from "./tree.ts";

function names(n: Node): number {
  let c = n.name.length;
  for (const k of n.kids) c += names(k);
  return c;
}
parentPort!.postMessage(names(workerData as Node));
