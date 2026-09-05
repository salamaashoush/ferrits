// The worker's own file. It answers each message with the number it was sent,
// so what the parent prints is an order rather than a computation.
import { parentPort } from "node:worker_threads";

parentPort!.on("message", (n: number) => {
  parentPort!.postMessage(n);
});
