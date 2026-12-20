import { Window } from "ferrits:window";
import { window as graphics, draw, frame } from "@ferrits/raylib";
import { RAYWHITE } from "@ferrits/math/colors";
import { document } from "ferrits:dom";

const window = new Window({ width: 100, height: 80, highDpi: false });
graphics.open(160, 100, "Salama");
if (document.querySelectorAll("canvas").length !== 2) throw new Error("renderers shared a canvas accidentally");
window.requestFocus();
if (!window.focused || graphics.focused) throw new Error("focus was not isolated by canvas");
let frames = 0;
await frame(() => {
  draw.clear(RAYWHITE);
  if (++frames === 2) graphics.close();
});
if (window.closed || window.width !== 100) throw new Error("graphics close destroyed its peer");
if (document.querySelectorAll("canvas").length !== 1) throw new Error("graphics canvas was not removed");
window.resize(120, 90);
if (window.pixelWidth !== 120) throw new Error("peer no longer responds after graphics close");
window.close();
console.log("window gfx: ok");
