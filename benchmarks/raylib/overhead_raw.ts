// The same frame as `overhead_shaped.ts`, written against raylib's own names
// and raylib's own loop, which is what the shaped layer is measured against.
//
//     ferrits build --release benchmarks/raylib/overhead_raw.ts
//     ./overhead_raw               every kind of draw
//     ./overhead_raw tex           one kind: tex, circle, rect or text
//     ./overhead_raw empty         the loop alone

import { initWindow, closeWindow, windowShouldClose, beginDrawing, endDrawing, clearBackground, pumpLoop, genImageChecked, loadTextureFromImage, drawTextureV, drawCircleV, drawRectangleRec, getFontDefault, drawTextEx } from "@ferrits/raylib/raylib";
import { Vector2, Rectangle } from "@ferrits/math/linear";
import { Color, RAYWHITE, RED, BLACK, WHITE } from "@ferrits/math/colors";

const kind = process.argv[2] ?? "all";
const frames = kind === "empty" ? 2000 : 100;
initWindow(320, 240, "overhead");
const tex = loadTextureFromImage(genImageChecked(32, 32, 8, 8, RED, BLACK));
const font = getFontDefault();
const tint = new Color(200, 100, 50, 255);
let n = 0;
while (!windowShouldClose()) {
  beginDrawing();
  clearBackground(RAYWHITE);
  if (kind === "tex" || kind === "all") for (let i = 0; i < 2000; i++) drawTextureV(tex, new Vector2(i % 300, (i * 7) % 220), WHITE);
  if (kind === "circle" || kind === "all") for (let i = 0; i < 500; i++) drawCircleV(new Vector2(i % 310, (i * 3) % 230), 4, tint);
  if (kind === "rect" || kind === "all") for (let i = 0; i < 300; i++) drawRectangleRec(new Rectangle(i % 300, (i * 5) % 220, 6, 6), tint);
  if (kind === "text" || kind === "all") for (let i = 0; i < 100; i++) drawTextEx(font, "overhead", new Vector2(i % 200, (i * 11) % 220), 20, 2, BLACK);
  endDrawing();
  pumpLoop(0);
  if (++n === frames) break;
}
closeWindow();
console.log(`${n} frames`);
