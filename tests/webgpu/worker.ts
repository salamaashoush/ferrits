// Live RTX 5090 test: WebGPU compute pipeline & buffer readback inside a Worker thread.
import { strictEqual } from "node:assert";
import { Worker } from "node:worker_threads";

async function main(): Promise<void> {
  const result = await new Promise<number>((resolve, reject) => {
    const worker = new Worker(new URL("./worker/compute_worker.ts", import.meta.url));
    worker.on("message", (val: number) => {
      worker.terminate();
      resolve(val);
    });
    worker.on("error", (err: Error) => reject(err));
  });
  // (1 + 2 + 3 + 4) * 10 = 100
  strictEqual(result, 100);
  console.log("webgpu worker compute: ok");
}

await main();
