// A frame loop and the event loop, sharing one thread and neither giving
// anything up.
//
// This is the design claim `lib/@ferrits/raylib/loop.ts` makes, written as a program that
// checks it. A window draws at the display's rate while an HTTP server runs, a
// `setInterval` ticks and a `fetch` goes out, and the numbers at the end say
// whether any of them waited on the others.
//
// The two answers it is written against:
//
//   * **Blocking in the swap** would give perfect frames and make the fetch
//     take up to a whole frame -- 16 ms at 60 Hz -- because nothing else runs
//     while the driver waits for the display.
//   * **Pacing with `setTimeout`** would never block and would cap the frame
//     rate at whatever interval was picked, rounded up to a whole millisecond.
//
// What it does instead is take the deadline from the monitor and spend what is
// left of the frame waiting on the event loop's own descriptors, so a byte
// that arrives wins immediately and the frame wins otherwise.
//
//     ferrits run examples/raylib/coexist.ts

import { window, draw, frame } from "@ferrits/raylib";
import { Vector2 } from "@ferrits/math/linear";
import { RAYWHITE, BLACK, DARKGRAY } from "@ferrits/math/colors";
import { createServer } from "node:http";

const server = createServer((_req, res) => {
  res.end("pong");
});
await new Promise<void>((done) => server.listen(38911, () => done()));

let ticks = 0;
const timer = setInterval(() => {
  ticks++;
}, 16);

let frames = 0;
let fetchMs = -1;
let fetchDone = false;

// Fired from inside the loop, once it is running.
setTimeout(() => {
  const t0 = performance.now();
  void fetch("http://127.0.0.1:38911/").then(async (r) => {
    await r.text();
    fetchMs = performance.now() - t0;
    fetchDone = true;
  });
}, 200);

window.open(360, 200, "a frame loop and an event loop");
const t0 = performance.now();

await frame(() => {
  frames++;
  draw.clear(RAYWHITE);
  draw.text(`${frames} frames`, new Vector2(14, 20), { size: 18 });
  draw.text(`${ticks} timer ticks`, new Vector2(14, 48), { size: 18, color: DARKGRAY });
  draw.text(fetchDone ? `fetch took ${fetchMs.toFixed(1)} ms` : "fetch pending",
            new Vector2(14, 76), { size: 18, color: DARKGRAY });
  draw.fps(new Vector2(280, 20));
  if (frames > 180) window.close();
});

const secs = (performance.now() - t0) / 1000;
clearInterval(timer);
server.close();

// `setTimeout` clamps to a millisecond and a 16 ms interval drifts a little
// upward, so a few more ticks than the arithmetic is right and a few less
// would mean the loop was starving them.
const expected = Math.round(secs * 62);
console.log(`frames:  ${frames} in ${secs.toFixed(2)}s = ${(frames / secs).toFixed(1)} fps`);
console.log(`timers:  ${ticks} ticks of a 16 ms interval, about ${expected} expected`);
console.log(`fetch:   ${fetchDone ? `${fetchMs.toFixed(1)} ms` : "never completed"}`);

if (!fetchDone) {
  console.log("\nthe fetch never completed: the loop is being starved");
  process.exit(1);
}
// A blocked loop would answer this in a frame, not in a fraction of one.
if (fetchMs > 8) {
  console.log(`\nthe fetch waited ${fetchMs.toFixed(1)} ms, which is most of a frame`);
  process.exit(1);
}
if (ticks < expected * 0.8) {
  console.log("\nthe timer is behind: the loop is not pumping it");
  process.exit(1);
}
console.log("\ncoexist: ok");
