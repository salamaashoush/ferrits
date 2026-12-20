// The path members, the styles that persist across frames, and the metrics.
//
// It draws into a window because that is where a canvas is: what is checked
// is the answers, which are the same whether anyone is looking.

import { Window } from "ferrits:window";
import { getContext, Path2D } from "ferrits:canvas";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

const window = new Window({ width: 640, height: 400, title: "salama canvas paths" });
const surface = await getContext(window);
check(surface.fontFamilies > 0, "the platform has fonts");

if (await window.nextFrame() === null) throw new Error("no frame");
const ctx = surface.begin(window.pixelWidth, window.pixelHeight);

// A square through the path members, and the point tests that read it back.
ctx.beginPath();
ctx.moveTo(100, 100);
ctx.lineTo(300, 100);
ctx.lineTo(300, 300);
ctx.lineTo(100, 300);
ctx.closePath();
check(ctx.isPointInPath(200, 200), "the middle of the square is inside it");
check(!ctx.isPointInPath(50, 50), "a point outside it is outside it");
ctx.fillStyle = "#4488ff";
ctx.fill();

ctx.lineWidth = 12;
ctx.strokeStyle = "rgb(255, 120, 60)";
ctx.stroke();
check(ctx.isPointInStroke(100, 200), "the edge is inside the stroke");
check(!ctx.isPointInStroke(200, 200), "the middle is not");

// A kept path, drawn twice at two places.
const blob = new Path2D();
blob.arc(0, 0, 40, 0, Math.PI * 2);
blob.closePath();
ctx.save();
ctx.translate(420, 140);
ctx.fillStyle = "#88dd66";
ctx.fill(blob);
ctx.restore();
check(ctx.isPointInPath(blob, 0, 0), "the circle contains its own centre");

// Curves, an arc and a rounded rectangle all reach the same builder.
ctx.beginPath();
ctx.moveTo(420, 240);
ctx.quadraticCurveTo(480, 200, 540, 240);
ctx.bezierCurveTo(560, 280, 480, 320, 420, 300);
ctx.arcTo(400, 280, 420, 240, 20);
ctx.stroke();

ctx.beginPath();
ctx.roundRect(60, 330, 200, 50, 12);
ctx.ellipse(500, 350, 60, 24, 0.3, 0, Math.PI * 2);
ctx.fillStyle = "rgba(200, 120, 255, 0.8)";
ctx.fill();

// The metrics, and the alignment the standard keeps on the context.
ctx.font = "32px sans-serif";
const metrics = ctx.measureText("Canvas");
check(metrics.width > 0, "a measured string has a width");
check(metrics.actualBoundingBoxAscent > 0, "and an ascent above the baseline");
check(metrics.fontBoundingBoxDescent >= 0, "and the font's descent under it");
const wide = ctx.measureText("Canvas Canvas");
check(wide.width > metrics.width, "a longer string is wider");

ctx.textAlign = "center";
ctx.textBaseline = "middle";
ctx.fillStyle = "white";
ctx.fillText("centred", 320, 60);
ctx.globalAlpha = 0.5;
ctx.fillText("and half there", 320, 95);
ctx.globalAlpha = 1;
surface.present();

// The context is one object for the life of the canvas, and its state
// survives the frame the way a page's does.
if (await window.nextFrame() !== null) {
  const again = surface.begin(window.pixelWidth, window.pixelHeight);
  check(again === ctx, "one context a canvas");
  check(again.textAlign === "center", "the alignment survived the frame");
  check(again.font === "32px sans-serif", "and so did the font");
  check(again.lineWidth === 12, "and the line width");
  surface.present();
}

console.log("canvas paths: ok");
window.close();
