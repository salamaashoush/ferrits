// The worker half of `examples/leaks/workers.ts`. In a directory of its own
// because `examples/leaks/*.ts` is a glob every gate walks, and this file is
// not a program: on the main thread `parentPort` is null and the first line
// would throw.
import { parentPort, workerData } from "node:worker_threads";

const shared = new Int32Array(workerData!);

parentPort!.on("message", (n: number) => {
  Atomics.store(shared, 0, n);
  parentPort!.postMessage(Atomics.load(shared, 0) + 1);
});
