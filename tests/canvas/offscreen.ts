// OffscreenCanvas, with no window at all: drawn into, read back, drawn into
// another, turned into an image and into a file, on the device every canvas
// on this thread shares.
//
// Every check reads pixels, because a canvas that drew nothing and a canvas
// that drew the right thing answer the same to everything else.

import { OffscreenCanvas, Path2D, ImageData, createImageBitmap,
  type OffscreenCanvasRenderingContext2D } from "ferrits:canvas";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

function pixel(ctx: OffscreenCanvasRenderingContext2D, x: number, y: number): string {
  const d = ctx.getImageData(x, y, 1, 1).data;
  return d[0] + "," + d[1] + "," + d[2] + "," + d[3];
}

function make(width: number, height: number, frequent: boolean): OffscreenCanvasRenderingContext2D {
  const canvas = new OffscreenCanvas(width, height);
  const ctx = canvas.getContext("2d", { willReadFrequently: frequent });
  if (ctx === null) throw new Error("no 2d context");
  return ctx;
}

// Both kinds of canvas, on the device and in memory, draw the same pixels.
for (const frequent of [false, true]) {
  const ctx = make(64, 32, frequent);
  check(pixel(ctx, 1, 1) === "0,0,0,0", "a new canvas is transparent black");
  ctx.fillStyle = "hsl(120deg 100% 25%)";
  ctx.fillRect(0, 0, 32, 32);
  ctx.fillStyle = "rgb(255 0 0 / 50%)";
  ctx.fillRect(32, 0, 32, 32);
  check(pixel(ctx, 4, 4) === "0,128,0,255", "hsl() fills " + pixel(ctx, 4, 4));
  check(pixel(ctx, 40, 4) === "255,0,0,128", "a translucent fill " + pixel(ctx, 40, 4));
  check(ctx.getContextAttributes().willReadFrequently === frequent, "the attributes say which");
}

const ctx = make(64, 64, false);
const canvas = ctx.canvas;

// The colours as the standard reads them back.
ctx.fillStyle = "cornflowerblue";
check(ctx.fillStyle === "#6495ed", "a named colour reads back as hex: " + ctx.fillStyle);
ctx.fillStyle = "rgba(10, 20, 30, 0.5)";
check(ctx.fillStyle === "rgba(10, 20, 30, 0.5)", "a translucent one as rgba: " + ctx.fillStyle);
ctx.fillStyle = "not a colour";
check(ctx.fillStyle === "rgba(10, 20, 30, 0.5)", "an unparseable one changes nothing");

// The font shorthand, in pixels, with the line height gone.
ctx.font = "italic bold 12pt/30px Georgia, serif";
check(ctx.font === "italic bold 16px Georgia, serif", "font reads back: " + ctx.font);
ctx.font = "nonsense";
check(ctx.font === "italic bold 16px Georgia, serif", "a bad font changes nothing");

// Text metrics measured from the baseline the context names.
ctx.font = "20px sans-serif";
ctx.textBaseline = "alphabetic";
const m = ctx.measureText("Hello");
check(m.width > 20 && m.alphabeticBaseline === 0, "alphabetic metrics " + m.width);
check(m.emHeightAscent + m.emHeightDescent > 19.9 && m.emHeightAscent + m.emHeightDescent < 20.1,
  "the em box is the size");
ctx.textBaseline = "top";
check(Math.abs(ctx.measureText("Hello").fontBoundingBoxAscent) < 0.001,
  "from the top, the ascent is nought");
ctx.textBaseline = "alphabetic";

// maxWidth squeezes: nothing lands past it.
ctx.clearRect(0, 0, 64, 64);
ctx.fillStyle = "black";
ctx.fillText("WWWWWWWWWWWW", 0, 40, 20);
check(pixel(ctx, 40, 34) === "0,0,0,0", "text past maxWidth " + pixel(ctx, 40, 34));

// A path from SVG data, and one corner of a rounded rectangle left square.
ctx.clearRect(0, 0, 64, 64);
const square = new Path2D("M 10 10 H 30 V 30 H 10 Z");
check(ctx.isPointInPath(square, 20, 20) && !ctx.isPointInPath(square, 5, 5), "an SVG path");
ctx.fillStyle = "#00f";
ctx.fill(square);
check(pixel(ctx, 20, 20) === "0,0,255,255", "the SVG path fills");
ctx.beginPath();
ctx.fillStyle = "#0f0";
ctx.roundRect(32, 32, 32, 32, [0, 16, 16, 16]);
ctx.fill();
check(pixel(ctx, 33, 33) === "0,255,0,255", "a square corner is filled");
check(pixel(ctx, 63, 63) === "0,0,0,0", "a round one is not");

// One canvas drawn into another, both ways between device and memory.
const sprite = make(8, 8, true);
sprite.fillStyle = "#ff0";
sprite.fillRect(0, 0, 8, 8);
ctx.clearRect(0, 0, 64, 64);
ctx.drawImage(sprite.canvas, 0, 0);
ctx.drawImage(sprite.canvas, 0, 0, 8, 8, 20, 20, 16, 16);
check(pixel(ctx, 4, 4) === "255,255,0,255", "a canvas in memory draws onto one on the device");
check(pixel(ctx, 34, 34) === "255,255,0,255", "and scales");
const back = make(64, 64, true);
back.drawImage(canvas, 0, 0);
check(pixel(back, 4, 4) === "255,255,0,255", "and the device's comes back into memory");

// An image taken leaves the canvas empty and draws what was there.
const taken = canvas.transferToImageBitmap();
check(taken.width === 64 && taken.height === 64, "the bitmap is the canvas's size");
check(pixel(ctx, 4, 4) === "0,0,0,0", "the canvas is empty after");
ctx.drawImage(taken, 0, 0);
check(pixel(ctx, 4, 4) === "255,255,0,255", "the bitmap draws what was taken");

// A pattern under a transform, sampled the way `imageSmoothingEnabled` says:
// smoothed, the scaled texel's edge is blended with the empty one beside it.
ctx.clearRect(0, 0, 64, 64);
ctx.imageSmoothingEnabled = false;
const tile = make(2, 2, true);
tile.fillStyle = "#f00";
tile.fillRect(0, 0, 1, 1);
const pattern = ctx.createPattern(tile.canvas, "repeat");
if (pattern === null) throw new Error("no pattern");
pattern.setTransform({ a: 8, d: 8 });
ctx.fillStyle = pattern;
ctx.fillRect(0, 0, 32, 32);
check(pixel(ctx, 4, 4) === "255,0,0,255", "the scaled tile's red square " + pixel(ctx, 4, 4));
check(pixel(ctx, 12, 4) === "0,0,0,0", "and its empty one beside it");
ctx.imageSmoothingEnabled = true;

// A file and back, and an image cropped, scaled and flipped.
ctx.clearRect(0, 0, 64, 64);
ctx.fillStyle = "#123456";
ctx.fillRect(0, 0, 64, 32);
const png = await canvas.convertToBlob();
check(png.type === "image/png" && png.size > 0, "a PNG");
const jpeg = await canvas.convertToBlob({ type: "image/jpeg", quality: 0.9 });
check(jpeg.type === "image/jpeg" && jpeg.size > 0, "a JPEG");
const decoded = await createImageBitmap(png);
check(decoded.width === 64 && decoded.height === 64, "the PNG decodes at its size");
const flipped = await createImageBitmap(decoded, 0, 0, 64, 64,
  { imageOrientation: "flipY", resizeWidth: 32, resizeHeight: 32 });
check(flipped.width === 32 && flipped.height === 32, "resized");
const shown = make(32, 32, true);
shown.drawImage(flipped, 0, 0);
check(pixel(shown, 4, 28) === "18,52,86,255", "the flip put the colour at the bottom " + pixel(shown, 4, 28));
check(pixel(shown, 4, 4) === "0,0,0,0", "and the empty half at the top");

// ImageData, round trip.
const data = new ImageData(2, 1);
data.data[0] = 200; data.data[3] = 255;
data.data[6] = 100; data.data[7] = 255;
ctx.putImageData(data, 10, 50);
check(pixel(ctx, 10, 50) === "200,0,0,255" && pixel(ctx, 11, 50) === "0,0,100,255", "putImageData");

// Resizing is a new bitmap and the state back at its defaults.
ctx.fillStyle = "#abcdef";
canvas.width = 16;
check(ctx.fillStyle === "#000000", "a resize resets the state");
check(pixel(ctx, 1, 1) === "0,0,0,0", "and the pixels");

// Sprites and whole-pixel rectangles are held and drawn as one mesh; the
// order the program drew them in is what the pixels have to show.
const order = make(64, 64, false);
const red = make(4, 4, true);
red.fillStyle = "#f00";
red.fillRect(0, 0, 4, 4);
const redBitmap = red.canvas.transferToImageBitmap();
order.fillStyle = "#00f";
order.fillRect(0, 0, 8, 8);
order.drawImage(redBitmap, 2, 2);
order.fillRect(3, 3, 1, 1);
order.drawImage(redBitmap, 20, 20, 8, 8);
order.fillStyle = "rgba(0, 255, 0, 0.5)";
order.fillRect(20, 20, 4, 4);
order.fillRect(40.5, 40, 4, 4);
check(pixel(order, 0, 0) === "0,0,255,255", "the first rectangle " + pixel(order, 0, 0));
check(pixel(order, 2, 2) === "255,0,0,255", "the sprite over it " + pixel(order, 2, 2));
check(pixel(order, 3, 3) === "0,0,255,255", "the rectangle after the sprite " + pixel(order, 3, 3));
check(pixel(order, 27, 27) === "255,0,0,255", "the sprite scaled to eight " + pixel(order, 27, 27));
check(pixel(order, 21, 21) === "127,128,0,255", "translucent green over it " + pixel(order, 21, 21));
check(pixel(order, 42, 42) === "0,255,0,128", "a rectangle off the pixel grid " + pixel(order, 42, 42));

// A path filled, stroked or clipped after a sprite, with nothing between to
// set the context's state, still comes after it.
const after = make(64, 16, false);
const box = new Path2D();
box.rect(0, 0, 4, 4);
after.fillStyle = "#00f";
after.strokeStyle = "#00f";
after.lineWidth = 2;
after.drawImage(redBitmap, 0, 0);
after.fill(box);
after.drawImage(redBitmap, 10, 0);
after.strokeRect(10, 0, 4, 4);
after.drawImage(redBitmap, 20, 0);
const line = new Path2D();
line.moveTo(20, 2);
line.lineTo(24, 2);
after.stroke(line);
after.drawImage(redBitmap, 30, 0);
const corner = new Path2D();
corner.rect(30, 0, 2, 2);
after.clip(corner);
after.drawImage(redBitmap, 30, 0);
check(pixel(after, 1, 1) === "0,0,255,255", "a path filled after a sprite " + pixel(after, 1, 1));
check(pixel(after, 10, 1) === "0,0,255,255", "a rectangle stroked after one " + pixel(after, 10, 1));
check(pixel(after, 21, 2) === "0,0,255,255", "a path stroked after one " + pixel(after, 21, 2));
check(pixel(after, 33, 3) === "255,0,0,255", "a clip set after one " + pixel(after, 33, 3));

// A rectangle over the whole canvas becomes a clear where it can, and it is
// the same pixels either way: under a clip it fills the clip, under a blend
// it blends, and a clear under a scale clears what the scale makes of it.
const whole = make(8, 8, false);
whole.fillStyle = "#f00";
whole.fillRect(0, 0, 8, 8);
whole.save();
const left = new Path2D();
left.rect(0, 0, 4, 8);
whole.clip(left);
whole.fillStyle = "#00f";
whole.fillRect(-10, -10, 100, 100);
whole.restore();
check(pixel(whole, 1, 1) === "0,0,255,255" && pixel(whole, 6, 1) === "255,0,0,255",
  "a covering fill under a clip " + pixel(whole, 1, 1) + " " + pixel(whole, 6, 1));
whole.globalCompositeOperation = "multiply";
whole.fillStyle = "#808080";
whole.fillRect(0, 0, 8, 8);
whole.globalCompositeOperation = "source-over";
check(pixel(whole, 1, 1) === "0,0,128,255" && pixel(whole, 6, 1) === "128,0,0,255",
  "a covering fill under multiply " + pixel(whole, 1, 1) + " " + pixel(whole, 6, 1));
whole.scale(2, 2);
whole.clearRect(0, 0, 4, 4);
check(pixel(whole, 7, 7) === "0,0,0,0", "a scaled clear over the whole canvas " + pixel(whole, 7, 7));

// Parts of a sheet. Unsmoothed, a part scaled either way reads only its own
// texels; smoothed, the sampling is clamped to the part, so its edge does
// not take in the neighbour's colour.
const sheet = make(8, 4, true);
sheet.fillStyle = "#f00";
sheet.fillRect(0, 0, 4, 4);
sheet.fillStyle = "#00f";
sheet.fillRect(4, 0, 4, 4);
const sheetBitmap = sheet.canvas.transferToImageBitmap();
const parts = make(64, 16, false);
parts.imageSmoothingEnabled = false;
parts.drawImage(sheetBitmap, 4, 0, 4, 4, 0, 0, 16, 16);
parts.drawImage(sheetBitmap, 0, 0, 4, 4, 16, 0, 12, 8);
check(pixel(parts, 0, 0) === "0,0,255,255" && pixel(parts, 15, 15) === "0,0,255,255",
  "an unsmoothed part scaled by four " + pixel(parts, 15, 15));
check(pixel(parts, 16, 0) === "255,0,0,255" && pixel(parts, 27, 7) === "255,0,0,255",
  "and one scaled by three and two " + pixel(parts, 27, 7));
check(pixel(parts, 28, 0) === "0,0,0,0" && pixel(parts, 16, 8) === "0,0,0,0",
  "and nothing past it " + pixel(parts, 28, 0));
parts.imageSmoothingEnabled = true;
parts.drawImage(sheetBitmap, 0, 0, 4, 4, 32, 0, 16, 16);
check(pixel(parts, 47, 8) === "255,0,0,255", "a smoothed part's edge " + pixel(parts, 47, 8));
const crowd = make(128, 128, false);
for (let i = 0; i < 20000; i++) crowd.drawImage(redBitmap, i % 124, Math.floor(i / 124) % 124);
check(pixel(crowd, 100, 100) === "255,0,0,255", "twenty thousand sprites, over a mesh's limit");
check(pixel(crowd, 127, 127) === "0,0,0,0", "and none past where they were put");

// The contexts a canvas does and does not answer.
const other = new OffscreenCanvas(4, 4);
check(other.getContext("webgl") === null, "no WebGL");
const renderer = other.getContext("bitmaprenderer");
if (renderer === null) throw new Error("no bitmap renderer");
check(other.getContext("2d") === null, "one kind of context a canvas");
renderer.transferFromImageBitmap(await createImageBitmap(data));
check(renderer.canvas === other, "the renderer's canvas");

console.log("canvas offscreen: ok");
