// The frame loop and the event loop sharing one thread, in a page or on a
// desktop: what `examples/raylib/coexist.ts` claims, less the server and the
// fetch a page has not got. A window draws at the display's rate while a 16 ms
// interval ticks, and the numbers at the end say whether either waited on
// the other. Under a browser the frame is `requestAnimationFrame`'s and the
// interval is the page's own `setTimeout`, so this is the loop hosted by the
// page's schedulers and held to the same counts.
//
//     ferrits run benchmarks/raylib/pace.ts
//     ferrits run --target wasm32-browser benchmarks/raylib/pace.ts

import { window, draw, frame } from "@ferrits/raylib";
import { Vector2 } from "@ferrits/math/linear";
import { RAYWHITE, DARKGRAY } from "@ferrits/math/colors";

let ticks = 0;
const timer = setInterval(() => {
  ticks++;
}, 16);

let frames = 0;
window.open(360, 200, "a frame loop and an event loop");
const t0 = performance.now();

await frame(() => {
  frames++;
  draw.clear(RAYWHITE);
  draw.text(`${frames} frames`, new Vector2(14, 20), { size: 18 });
  draw.text(`${ticks} timer ticks`, new Vector2(14, 48), { size: 18, color: DARKGRAY });
  if (frames > 180) window.close();
});

const secs = (performance.now() - t0) / 1000;
clearInterval(timer);

// `setTimeout` clamps to a millisecond and a 16 ms interval drifts a little
// upward, so a few more ticks than the arithmetic is right and a few less
// would mean the loop was starving them.
const expected = Math.round(secs * 62);
console.log(`frames:  ${frames} in ${secs.toFixed(2)}s = ${(frames / secs).toFixed(1)} fps`);
console.log(`timers:  ${ticks} ticks of a 16 ms interval, about ${expected} expected`);

if (ticks < expected * 0.8) {
  console.log("\nthe timer is behind: the loop is not pumping it");
  process.exit(1);
}
if (frames / secs < 30) {
  console.log("\nthe frames are behind: the display's rate is not being kept");
  process.exit(1);
}
console.log("\npace: ok");
