// Run as a worker and imported by the thread that starts it, which is two
// evaluations of one file: the main thread's, where `parentPort` is null, and
// the worker's. Its imports are written the other way round from the main
// file's, so the two threads evaluate the modules under it in two orders.
import { isMainThread, parentPort, threadId } from "node:worker_threads";
import { greeting } from "./names.ts";
import { bump, describe, Tally } from "./state.ts";
import { evaluated } from "./trace.ts";

let started = 0;

export function begin(): number {
  started += 1;
  return started;
}

evaluated.push(isMainThread ? "work on main" : "work on a worker");

const port = parentPort;
if (port) {
  port.on("message", (who: string) => {
    begin();
    bump(who);
    Tally.add(threadId);
    port.postMessage(`${greeting({ name: who })} started=${started} ${describe()} evaluated=${evaluated.join(",")}`);
    if (who === "last") port.close();
  });
}
