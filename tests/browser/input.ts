// A real mouse event reaching raylib in a page.
//
// `interact.ts` drives the graphics through automation events, which never
// touch the page's own input path, and that path was silently off for a
// while: the host had two methods named `listen` and the DOM's won. This
// dispatches a `mousedown` on the canvas through `ferrits:dom`, as a person's
// click would arrive, and reads it back through `ferrits:raylib` on the next
// frame, so the wiring from the page's event to `CORE.Input` is what is held.

import { window as win, draw, frame, mouse } from "@ferrits/raylib";
import { Vector2 } from "@ferrits/math/linear";
import { RAYWHITE } from "@ferrits/math/colors";
import { document, HTMLCanvasElement, MouseEvent } from "ferrits:dom";

let failures = 0;

function check(name: string, got: string, want: string): void {
  const ok = got === want;
  if (!ok) failures++;
  console.log(`${ok ? "ok  " : "FAIL"}  ${name}${ok ? "" : `: ${got} != ${want}`}`);
}

win.open(320, 200, "input");
const canvas = HTMLCanvasElement.from(document.getElementById("ferrits")!);
check("the canvas is the window", `${canvas.width}x${canvas.height}`, "320x200");

function press(type: string, x: number, y: number): void {
  const rect = canvas.getBoundingClientRect();
  const ev = MouseEvent.from(document.createEvent("MouseEvent"));
  ev.initMouseEvent(type, true, true, null, 1, 0, 0, rect.left + x, rect.top + y, false, false, false, false, 0, null);
  canvas.dispatchEvent(ev);
}

let frames = 0;
let pressedAt = "";
let releasedAt = "";
await frame(() => {
  frames++;
  draw.clear(RAYWHITE);
  if (frames === 2) press("mousedown", 100, 50);
  if (frames === 3) {
    pressedAt = `${mouse.down(0)} ${Math.round(mouse.position.x)},${Math.round(mouse.position.y)}`;
    press("mouseup", 100, 50);
  }
  if (frames === 4) releasedAt = `${mouse.down(0)}`;
  if (frames === 5) win.close();
});

check("a mousedown on the canvas is the left button at its point", pressedAt, "true 100,50");
check("and a mouseup lets it go", releasedAt, "false");

console.log(failures === 0 ? "\ninput: ok" : `\ninput: ${failures} failed`);
if (failures > 0) process.exit(1);
