import { parentPort, threadName, threadId } from "node:worker_threads";

// The name this thread was given, which `new Worker` set and which `top` and
// a profile also show.
parentPort!.on("message", (n: number) => {
  parentPort!.postMessage(threadName + " " + threadId + " " + n * 2);
  // Nothing more is coming, so this end stops holding the worker's loop up
  // and the thread runs out of work. Without it the process would wait for a
  // message nobody is going to send.
  parentPort!.unref();
});
