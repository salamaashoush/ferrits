import { parentPort, workerData } from "node:worker_threads";

const how = workerData as { kind: string; text: string };
parentPort?.postMessage(`throws ${how.kind}`);
if (how.kind === "range") throw new RangeError(how.text);
if (how.kind === "later") {
  setTimeout(() => {
    throw new Error(how.text);
  }, 2);
}
