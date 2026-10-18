import { parentPort, workerData } from "node:worker_threads";
import type { Node } from "./tree.ts";
function count(n: Node): number {
  let c = 1;
  for (const k of n.kids) c += count(k);
  return c;
}
parentPort!.postMessage(count(workerData as Node));
