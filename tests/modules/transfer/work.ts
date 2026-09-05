import { parentPort } from "node:worker_threads";

interface Job {
  name: string;
  bytes: ArrayBuffer;
}

parentPort!.on("message", (job: Job) => {
  const v = new Uint8Array(job.bytes);
  parentPort!.postMessage(job.name + " " + job.bytes.byteLength + " " + v[0] + "," + v[1]);
});
