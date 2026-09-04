// `online`, which is the third thing a `Worker` emits and the one that says
// the thread is running its own code.
//
// Node fires it when the worker begins executing JavaScript. Here the worker
// posts it through the same queue a message goes through, from the worker
// thread, just before its module body runs, so the ordering the program can
// observe is fixed rather than a schedule: `online` before every message from
// that worker, and `exit` after all of them.
//
// The parent's `postMessage` on the line after `new Worker` is the case that
// pins the other half. The thread has not reached its first statement yet, so
// the message waits on the worker and is drained once it has a loop; what must
// not happen is `online` arriving after the answer to a message sent before it.
import { Worker } from "node:worker_threads";

const seen: string[] = [];

const w = new Worker(new URL("./work.ts", import.meta.url));

w.on("online", () => {
  seen.push("online");
});

w.on("message", (n: number) => {
  seen.push("message:" + n);
  if (n === 3) w.terminate();
});

w.on("exit", (code: number) => {
  seen.push("exit:" + code);
  console.log(seen.join(" "));
});

for (let i = 1; i <= 3; i++) w.postMessage(i);
