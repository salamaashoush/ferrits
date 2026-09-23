import { parentPort } from "node:worker_threads";

// Pending when the parent stops it, so the loop has something to let go of.
setTimeout(() => {}, 100000);
parentPort!.postMessage(1);
