// A program that runs itself on a thread, `new Worker(new URL(import.meta.url))`,
// and tells the two ends apart by `isMainThread`. Each thread evaluates the
// module for itself, so the counter is one on both.
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";

let started = 0;
started++;

if (isMainThread) {
  const w = new Worker(new URL(import.meta.url), { workerData: { n: 21 } });
  w.on("message", (m: { doubled: number; started: number }) => {
    console.log("main got", m.doubled, "worker evaluated", m.started, "main evaluated", started);
    void w.terminate();
  });
} else {
  const { n } = workerData as { n: number };
  parentPort!.postMessage({ doubled: n * 2, started });
}
