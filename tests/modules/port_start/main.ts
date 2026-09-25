// A worker's `parentPort` is a port, and holds what the parent sends until
// the worker's own `message` listener starts it, however late that is. The
// parent's `Worker` is not one: node re-emits its port's messages from a
// listener of its own, so it hears only what arrives while it listens.
import { Worker } from "node:worker_threads";

const w = new Worker(new URL("./work.ts", import.meta.url));
w.postMessage(1);
w.postMessage(2);
w.on("message", (text: string) => {
  console.log("the worker heard:", text);
  w.terminate();
});
