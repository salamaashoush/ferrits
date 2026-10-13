import { parentPort, workerData } from "node:worker_threads";

// Says what it was handed and is done: nothing is left listening, so the
// thread ends by itself with code 0.
parentPort?.postMessage(`quiet ${typeof workerData} ${String(workerData)}`);
