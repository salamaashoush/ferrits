// The worker's own file, which is an entry point of this binary rather than
// something a module loader goes and finds. Its top level is the second
// thread's first statement.
import { parentPort, isMainThread, threadId } from "node:worker_threads";

// Per thread, because nothing but `new Worker` reaches this file: two workers
// running it would each get their own. See `NEXT-CONCURRENCY.md`.
let seen = 0;

console.log("worker: main=" + isMainThread + " thread=" + threadId);

parentPort!.on("message", (n: number) => {
  seen++;
  parentPort!.postMessage(n * n);
  if (n === 0) parentPort!.postMessage(-seen);
});
