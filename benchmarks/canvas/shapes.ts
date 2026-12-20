// A frame of Canvas 2D with no window: circles through `arc` and `fill`,
// a rectangle for every eight, and forty strings through `fillText`, into an
// `OffscreenCanvas` of 1024 by 768. `shapes.cc` is the same frame against
// Skia in C++, and the two are the comparison; `README.md` has the commands.
//
// Each frame ends the turn it was drawn in, which is when a canvas with no
// window hands its recording to the device, the way a page's
// `OffscreenCanvas` commits at the end of a task.

import { OffscreenCanvas } from "ferrits:canvas";

const COLOURS = ["#e6194b", "#3cb44b", "#ffe119", "#4363d8",
  "#f58231", "#911eb4", "#46f0f0", "#f032e6"];

function number(name: string, fallback: number): number {
  const text = process.env[name];
  return text === undefined || text === "" ? fallback : Number.parseInt(text, 10);
}

const shapes = number("FERRITS_SHAPES", 4000);
const frames = number("FERRITS_FRAMES", 120);

const canvas = new OffscreenCanvas(1024, 768);
const ctx = canvas.getContext("2d");
if (ctx === null) throw new Error("no 2d context");
ctx.font = "14px sans-serif";

function nextTurn(): Promise<void> {
  return new Promise(resolve => setTimeout(resolve, 0));
}

let start = 0;
for (let frame = 0; frame < frames; frame++) {
  if (frame === 1) start = process.cpuUsage().user + process.cpuUsage().system;
  ctx.clearRect(0, 0, 1024, 768);
  for (let i = 0; i < shapes; i++) {
    const t = frame * 0.02 + i * 0.37;
    const x = 512 + Math.cos(t) * (100 + (i % 400));
    const y = 384 + Math.sin(t * 1.3) * (80 + (i % 300));
    ctx.fillStyle = COLOURS[i & 7]!;
    ctx.beginPath();
    ctx.arc(x, y, 6, 0, Math.PI * 2);
    ctx.fill();
    if ((i & 7) === 0) ctx.fillRect(x, y, 10, 4);
  }
  ctx.fillStyle = "#ffffff";
  for (let i = 0; i < 40; i++) ctx.fillText("shape " + i + ", frame " + frame, 10, 20 + i * 18);
  await nextTurn();
}
const used = process.cpuUsage();
const elapsed = (used.user + used.system - start) / 1000;
console.log("frames " + frames);
console.log("shapes " + shapes);
console.log("ms a frame " + (elapsed / Math.max(1, frames - 1)).toFixed(3));
