// OffscreenCanvas 2D rendering inside a pthread Worker thread over Skia Graphite + Dawn.

import { Worker } from "node:worker_threads";

const result = await new Promise<string>((resolve, reject) => {
  const worker = new Worker(new URL("./worker/draw_worker.ts", import.meta.url));
  worker.on("message", (msg: string) => {
    worker.terminate();
    resolve(msg);
  });
  worker.on("error", (err: Error) => {
    worker.terminate();
    reject(err);
  });
});

if (result !== "224,80,32,255|16,160,240,255") {
  throw new Error(`unexpected worker canvas pixels: ${result}`);
}
console.log("canvas worker offscreen: ok");
