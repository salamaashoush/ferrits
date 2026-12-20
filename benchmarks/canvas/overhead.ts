// `benchmarks/raylib/overhead_shaped.ts`'s frame through Canvas 2D: 2,000
// sprites, 500 circles, 300 rectangles and 100 labels into a 320 by 240
// window. The raylib frame and this one are the measurement the plan names
// before anything of `ferrits:raylib` is replaced; `README.md` has the numbers.
//
//     ferrits build --release benchmarks/canvas/overhead.ts
//     ./overhead                 every kind of draw
//     ./overhead tex             one kind: tex, circle, rect or text
//     ./overhead empty 200       the loop alone, for that many frames

import { Window } from "ferrits:window";
import { getContext, OffscreenCanvas } from "ferrits:canvas";

const kind = process.argv[2] ?? "all";
const given = process.argv[3];
const frames = given !== undefined ? Number(given) : kind === "empty" ? 2000 : 100;

const window = new Window({ width: 320, height: 240, title: "overhead" });
const surface = await getContext(window);

// raylib's `Image.checked(32, 32, 8, 8, RED, BLACK)`, drawn once.
const checked = new OffscreenCanvas(32, 32);
const paint = checked.getContext("2d");
if (paint === null) throw new Error("no 2d context");
for (let y = 0; y < 4; y++) {
  for (let x = 0; x < 4; x++) {
    paint.fillStyle = (x + y) % 2 === 0 ? "#e62937" : "#000000";
    paint.fillRect(x * 8, y * 8, 8, 8);
  }
}
const tex = checked.transferToImageBitmap();

let n = 0;
while (n < frames) {
  if (await window.nextFrame() === null) break;
  const ctx = surface.begin(window.pixelWidth, window.pixelHeight);
  // The whole canvas, as raylib's `clear` is the whole framebuffer: a tiling
  // compositor sizes both windows to the tile, whatever they asked for.
  ctx.fillStyle = "#f5f5f5";
  ctx.fillRect(0, 0, window.pixelWidth, window.pixelHeight);
  if (kind === "tex" || kind === "all") for (let i = 0; i < 2000; i++) ctx.drawImage(tex, i % 300, (i * 7) % 220);
  ctx.fillStyle = "rgb(200, 100, 50)";
  if (kind === "circle" || kind === "all") {
    for (let i = 0; i < 500; i++) {
      ctx.beginPath();
      ctx.arc(i % 310, (i * 3) % 230, 4, 0, Math.PI * 2);
      ctx.fill();
    }
  }
  if (kind === "rect" || kind === "all") for (let i = 0; i < 300; i++) ctx.fillRect(i % 300, (i * 5) % 220, 6, 6);
  ctx.fillStyle = "#000000";
  if (kind === "text" || kind === "all") for (let i = 0; i < 100; i++) ctx.fillText("overhead", i % 200, (i * 11) % 220);
  surface.present();
  n++;
}
window.close();
console.log(`${n} frames`);
