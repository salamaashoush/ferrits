// What a thread calls itself, and what keeps a loop up.
//
// `new Worker(f, { name })` names the thread, and both ends can read it back:
// `threadName` inside and `w.threadName` outside. The name is also the one the
// operating system knows the thread by, so `top` and `perf` show it.
//
// `unref` is the other half. A worker holds its parent's loop from the moment
// it starts until it exits, and a port holds its own for as long as it has a
// `message` listener; either can say otherwise. The port's is an override
// rather than a hold given back, because a listener registered after it would
// take the hold again.
import { Worker, threadName, isMainThread } from "node:worker_threads";

console.log("main [" + threadName + "] " + isMainThread);

const w = new Worker(new URL("./work.ts", import.meta.url), { name: "cruncher" });
console.log("named [" + w.threadName + "]");

w.on("message", (answer: string) => {
  console.log("answer " + answer);
});
w.on("exit", (code: number) => {
  console.log("exit " + code);
});

w.postMessage(21);
