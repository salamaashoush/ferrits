import { parentPort } from "node:worker_threads";

const canvas = new OffscreenCanvas(32, 32);
const ctx = canvas.getContext("2d");
if (!ctx) throw new Error("worker OffscreenCanvas 2d context is null");

ctx.fillStyle = "#e05020";
ctx.fillRect(0, 0, 32, 32);
ctx.fillStyle = "#10a0f0";
ctx.fillRect(8, 8, 16, 16);

const bg = ctx.getImageData(2, 2, 1, 1);
const fg = ctx.getImageData(16, 16, 1, 1);
parentPort?.postMessage(
  `${bg.data[0]},${bg.data[1]},${bg.data[2]},${bg.data[3]}|${fg.data[0]},${fg.data[1]},${fg.data[2]},${fg.data[3]}`,
);
