// Gradients, patterns, images, the pixels under them, and the transform.
//
// The pixels are what makes this a test rather than a picture: a rectangle
// is filled, read back off the device and checked channel by channel, and
// the same bytes go out again through `putImageData`.

import { Window } from "ferrits:window";
import { getContext, ImageData, DOMMatrix, createImageBitmap, OffscreenCanvas } from "ferrits:canvas";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

const window = new Window({ width: 400, height: 300, title: "salama canvas paint" });
const surface = await getContext(window);
if (await window.nextFrame() === null) throw new Error("no frame");
const ctx = surface.begin(window.pixelWidth, window.pixelHeight);

// A gradient is kept and added to, and reading `fillStyle` gives it back
// rather than a colour: the standard's property holds the object.
const sky = ctx.createLinearGradient(0, 0, 0, 200);
sky.addColorStop(0, "#102040");
sky.addColorStop(1, "rgb(120, 180, 255)");
ctx.fillStyle = sky;
check(ctx.fillStyle === sky, "fillStyle answers the gradient it was given");
ctx.fillRect(0, 0, 400, 200);

// A stop added after the gradient has drawn, which the standard allows and
// which throws the built shader away.
sky.addColorStop(0.5, "#ffffff");
ctx.fillRect(200, 0, 200, 60);

const glow = ctx.createRadialGradient(100, 240, 2, 100, 240, 50);
glow.addColorStop(0, "#ffff88");
glow.addColorStop(1, "rgba(255, 200, 0, 0)");
ctx.fillStyle = glow;
ctx.fillCircle(100, 240, 50);

const ring = ctx.createConicGradient(0, 300, 240);
ring.addColorStop(0, "red");
ring.addColorStop(0.5, "blue");
ring.addColorStop(1, "red");
ctx.fillStyle = ring;
ctx.fillCircle(300, 240, 40);

// A string after a gradient puts the colour back, which is what assigning a
// string to `fillStyle` means.
ctx.fillStyle = "#ff0000";
check(typeof ctx.fillStyle === "string", "a colour replaces the gradient");

// The transform, out and back. `getTransform` answers what `setTransform`
// was given, and the inverse of a translation undoes it.
ctx.save();
ctx.setTransform(2, 0, 0, 2, 30, 40);
const matrix = ctx.getTransform();
check(matrix.a === 2 && matrix.d === 2, "the scale came back");
check(matrix.e === 30 && matrix.f === 40, "and the translation");
check(!matrix.isIdentity, "which is not the identity");
const back = matrix.inverse().multiply(matrix);
check(Math.abs(back.a - 1) < 1e-9 && Math.abs(back.e) < 1e-9, "a matrix undoes itself");
ctx.resetTransform();
check(ctx.getTransform().isIdentity, "and resetting leaves the identity");
ctx.restore();

// Dashes, shadow and a blend mode, all of which are state the context keeps.
ctx.setLineDash([12, 6]);
check(ctx.getLineDash().length === 2, "the dash pattern reads back");
ctx.setLineDash([5]);
check(ctx.getLineDash().length === 2, "an odd pattern is doubled");
ctx.lineDashOffset = 3;
check(ctx.lineDashOffset === 3, "and carries an offset");
ctx.strokeStyle = "white";
ctx.lineWidth = 3;
ctx.strokeRect(20, 220, 120, 60);
ctx.setLineDash([]);

ctx.shadowColor = "rgba(0, 0, 0, 0.6)";
ctx.shadowBlur = 8;
ctx.shadowOffsetX = 4;
ctx.shadowOffsetY = 4;
check(ctx.shadowBlur === 8 && ctx.shadowOffsetY === 4, "the shadow reads back");
ctx.fillStyle = "#ffcc00";
ctx.fillRect(200, 220, 60, 40);
ctx.shadowColor = "transparent";

ctx.globalCompositeOperation = "lighter";
check(ctx.globalCompositeOperation === "lighter", "the blend mode reads back");
ctx.globalCompositeOperation = "source-over";

// The pixels. A known colour is laid down, read back off the device and
// checked; those same bytes go out again somewhere else and read the same.
ctx.fillStyle = "rgb(20, 130, 200)";
ctx.fillRect(320, 20, 40, 40);
const read = ctx.getImageData(330, 30, 4, 4);
check(read.width === 4 && read.height === 4, "the rectangle asked for came back");
check(read.data.length === 64, "with four bytes a pixel");
check(Math.abs(read.data[0]! - 20) <= 2, "the red channel is what was drawn");
check(Math.abs(read.data[1]! - 130) <= 2, "and the green");
check(Math.abs(read.data[2]! - 200) <= 2, "and the blue");
check(read.data[3] === 255, "and it is opaque");

ctx.putImageData(read, 20, 20);
const again = ctx.getImageData(21, 21, 2, 2);
check(Math.abs(again.data[2]! - 200) <= 2, "and the same bytes read the same");

// `ImageData` a program made itself, which is a pattern's source once it is
// an image: a checker two pixels across, repeated.
const tile = new ImageData(2, 2);
for (let i = 0; i < 4; i++) {
  const dark = (i === 0 || i === 3);
  tile.data[i * 4] = dark ? 40 : 220;
  tile.data[i * 4 + 1] = dark ? 40 : 220;
  tile.data[i * 4 + 2] = dark ? 40 : 220;
  tile.data[i * 4 + 3] = 255;
}
check(tile.data.length === 16, "an ImageData holds its own pixels");
ctx.putImageData(tile, 370, 270);

// The same pixels as an image, which is what a pattern repeats and what
// `drawImage` scales.
const bitmap = await createImageBitmap(tile);
check(bitmap.width === 2 && bitmap.height === 2, "the bitmap is the size of its pixels");
ctx.drawImage(bitmap, 150, 240, 40, 40);
const checker = ctx.createPattern(bitmap, "repeat");
if (checker === null) throw new Error("a pattern over an image");
ctx.fillStyle = checker;
ctx.save();
ctx.scale(8, 8);
ctx.fillRect(28, 33, 5, 4);
ctx.restore();
ctx.fillStyle = "#000000";

// `reset()` puts the state back where it started.
ctx.font = "28px sans-serif";
ctx.globalAlpha = 0.25;
ctx.reset();
check(ctx.globalAlpha === 1, "reset put the alpha back");
check(ctx.font === "10px sans-serif", "and the font");
check(ctx.getLineDash().length === 0, "and emptied the dash pattern");
check(!ctx.isContextLost(), "and the context is still here");

// The default font is the standard's rather than Skia's, which are not the
// same size: what the property says is what the canvas draws.
const ten = ctx.measureText("measured");
ctx.font = "20px sans-serif";
const twenty = ctx.measureText("measured");
check(twenty.width > ten.width * 1.5, "the default font is ten pixels, not sixteen");

// `clearRect` over part of the canvas makes those pixels transparent, which
// filling with a transparent colour does not: under `lighter` it does
// nothing at all.
ctx.globalCompositeOperation = "lighter";
ctx.fillStyle = "rgb(200, 40, 40)";
ctx.fillRect(280, 20, 30, 30);
ctx.clearRect(288, 28, 14, 14);
ctx.globalCompositeOperation = "source-over";
const hole = ctx.getImageData(292, 32, 2, 2);
check(hole.data[3] === 0, "clearRect left transparent pixels behind");
const edge = ctx.getImageData(282, 22, 2, 2);
check(edge.data[3] === 255, "and left the rest of the rectangle alone");

ctx.imageSmoothingEnabled = false;
check(!ctx.imageSmoothingEnabled, "smoothing reads back");
ctx.imageSmoothingQuality = "high";
check(ctx.imageSmoothingQuality === "high", "and so does its quality");
ctx.imageSmoothingEnabled = true;

// `filter`, which is a chain of functions and is checked by what it does to
// the pixels rather than by what the property says.
ctx.filter = "grayscale(100%)";
check(ctx.filter === "grayscale(100%)", "the filter reads back");
ctx.fillStyle = "rgb(200, 40, 40)";
ctx.fillRect(340, 80, 20, 20);
const grey = ctx.getImageData(346, 86, 2, 2);
check(Math.abs(grey.data[0]! - grey.data[1]!) <= 2, "grayscale took the colour out");
check(Math.abs(grey.data[1]! - grey.data[2]!) <= 2, "on every channel");
check(grey.data[0]! > 40 && grey.data[0]! < 160, "and left a grey in between");

ctx.filter = "invert(1)";
ctx.fillStyle = "rgb(0, 0, 0)";
ctx.fillRect(370, 80, 20, 20);
const inverted = ctx.getImageData(376, 86, 2, 2);
check(inverted.data[0]! > 240, "invert turned black into white");

ctx.filter = "none";
check(ctx.filter === "none", "and the filter comes off");
ctx.filter = "not a filter(";
check(ctx.filter === "none", "an unreadable filter leaves the value alone");
ctx.filter = "blur(2px) brightness(1.4) hue-rotate(90deg)";
check(ctx.filter.startsWith("blur"), "a chain of functions is one value");
ctx.fillStyle = "rgb(30, 90, 180)";
ctx.fillRect(280, 110, 24, 24);
ctx.filter = "none";

// Font fallback: a family the platform picked for Latin has no Arabic, and
// without a second family every one of those characters is the same missing
// glyph and so the same width. Two that differ prove a face was found.
ctx.font = "32px sans-serif";
const alef = ctx.measureText("\u0627").width;
const meem = ctx.measureText("\u0645").width;
check(alef > 0 && meem > 0, "an Arabic character has a width");
check(Math.abs(alef - meem) > 0.5, "and two of them differ, so a face was found");

// Shaping, not mapping. Arabic joins, so the five letters of مرحبا take
// less room shaped than the same five measured one at a time: a cmap read a
// code point cannot produce that and neither can a fallback on its own.
const word = "\u0645\u0631\u062D\u0628\u0627";
let apart = 0;
for (const letter of word) apart += ctx.measureText(letter).width;
const joined = ctx.measureText(word).width;
check(joined > 0 && apart > 0, "both measure to something");
check(joined < apart, "the joined form is narrower than the letters apart");

// `letterSpacing` is the shaper's own tracking, so it is on the measure as
// well as on the drawing.
const plain = ctx.measureText("spacing").width;
ctx.letterSpacing = "10px";
check(ctx.letterSpacing === "10px", "letterSpacing reads back");
const spaced = ctx.measureText("spacing").width;
check(spaced > plain + 50, "and seven letters carry six gaps of ten");
ctx.letterSpacing = "0px";
check(Math.abs(ctx.measureText("spacing").width - plain) < 0.5, "and it comes off again");

// `wordSpacing` is added after every space rather than between glyphs.
const sentence = "one two three";
const tight = ctx.measureText(sentence).width;
ctx.wordSpacing = "20px";
const loose = ctx.measureText(sentence).width;
check(loose > tight + 30, "two spaces carry twenty each");
ctx.wordSpacing = "0px";

// The rest of the text properties, which the shaper reads.
ctx.direction = "rtl";
check(ctx.direction === "rtl", "direction reads back");
ctx.direction = "inherit";
ctx.fontKerning = "none";
check(ctx.fontKerning === "none", "fontKerning reads back");
ctx.fontKerning = "auto";
ctx.fontVariantCaps = "small-caps";
check(ctx.fontVariantCaps === "small-caps", "fontVariantCaps reads back");
ctx.fontVariantCaps = "normal";
ctx.textRendering = "geometricPrecision";
check(ctx.textRendering === "geometricPrecision", "textRendering reads back");
ctx.textRendering = "auto";
ctx.fontStretch = "condensed";
check(ctx.fontStretch === "condensed", "fontStretch reads back");
ctx.fontStretch = "normal";
ctx.lang = "ar";
check(ctx.lang === "ar", "lang reads back");
ctx.lang = "";

const identity = new DOMMatrix();
check(identity.isIdentity, "a new matrix is the identity");
check(identity.translate(5, 0).e === 5, "and translating moves it");

// A canvas with no window drawn into the window's: the two are on one
// device, which is the only way a Graphite image can cross between them.
const sprite = new OffscreenCanvas(4, 4);
const spriteContext = sprite.getContext("2d");
if (spriteContext === null) throw new Error("no offscreen context");
spriteContext.fillStyle = "#00ff00";
spriteContext.fillRect(0, 0, 4, 4);
ctx.setTransform(1, 0, 0, 1, 0, 0);
ctx.globalCompositeOperation = "source-over";
ctx.globalAlpha = 1;
ctx.drawImage(sprite, 380, 280);
const drawn = ctx.getImageData(381, 281, 1, 1).data;
check(drawn[1] === 255 && drawn[0] === 0 && drawn[2] === 0,
  "an offscreen canvas draws into the window: " + drawn.join(","));

surface.present();
console.log("canvas paint: ok");
window.close();
