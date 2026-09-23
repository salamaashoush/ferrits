import { parentPort } from "node:worker_threads";

parentPort!.postMessage("hello");
setTimeout(() => {
  throw new Error("nobody listens");
}, 10);
