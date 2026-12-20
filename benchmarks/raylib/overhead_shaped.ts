// The shaped layer held to the table: this frame through `ferrits:raylib`, and
// the same frame through raylib's own names in `overhead_raw.ts`. The two
// retire the same instructions and lower to the same calls, or the shape has
// started charging for itself; `docs/design/raylib.md` has the numbers and
// `golden.sh` holds the calls and the allocations.
//
//     ferrits build --release benchmarks/raylib/overhead_shaped.ts
//     ./overhead_shaped               every kind of draw
//     ./overhead_shaped tex           one kind: tex, circle, rect or text
//     ./overhead_shaped empty         the loop alone
//     ./overhead_shaped empty 200     the same, for that many frames

import { window, draw, frame, setFps, Texture, Image } from "@ferrits/raylib";
import { Vector2, Rectangle } from "@ferrits/math/linear";
import { Color, RAYWHITE, RED, BLACK } from "@ferrits/math/colors";

const kind = process.argv[2] ?? "all";
const given = process.argv[3];
const frames = given !== undefined ? Number(given) : kind === "empty" ? 2000 : 100;
window.open(320, 240, "overhead");
setFps(0);
const tex = Texture.fromImage(Image.checked(32, 32, 8, 8, RED, BLACK));
const tint = new Color(200, 100, 50, 255);
let n = 0;
await frame(() => {
  draw.clear(RAYWHITE);
  if (kind === "tex" || kind === "all") for (let i = 0; i < 2000; i++) tex.draw(new Vector2(i % 300, (i * 7) % 220));
  if (kind === "circle" || kind === "all") for (let i = 0; i < 500; i++) draw.circle(new Vector2(i % 310, (i * 3) % 230), 4, tint);
  if (kind === "rect" || kind === "all") for (let i = 0; i < 300; i++) draw.rect(new Rectangle(i % 300, (i * 5) % 220, 6, 6), tint);
  if (kind === "text" || kind === "all") for (let i = 0; i < 100; i++) draw.text("overhead", new Vector2(i % 200, (i * 11) % 220));
  if (++n === frames) window.close();
});
console.log(`${n} frames`);
