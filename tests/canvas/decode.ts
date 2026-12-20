// The image codecs, which are registered by a static initialiser and are
// therefore what `--gc-sections` takes out first: the shim is linked with
// only `ts_skia_*` exported and everything unreachable dropped, and a
// dropped PNG decoder is a program that links and then answers nothing.
//
// The bytes are here rather than beside this file because they are the
// fixture: four pixels, red across and blue down, small enough to read.

import { Window } from "ferrits:window";
import { getContext, createImageBitmap } from "ferrits:canvas";

function check(value: boolean, message: string): void {
  if (!value) throw new Error(message);
}

const PNG = new Uint8Array([
  137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82,
  0, 0, 0, 4, 0, 0, 0, 4, 8, 6, 0, 0, 0, 169, 241, 158,
  126, 0, 0, 0, 47, 73, 68, 65, 84, 120, 156, 21, 200, 65, 13, 0,
  48, 12, 195, 192, 192, 25, 136, 130, 8, 156, 0, 43, 191, 204, 149, 117,
  31, 171, 82, 251, 96, 68, 165, 97, 192, 200, 220, 8, 3, 70, 114, 99,
  25, 48, 178, 253, 29, 239, 41, 65, 178, 128, 123, 96, 0, 0, 0, 0,
  73, 69, 78, 68, 174, 66, 96, 130,
]);

const window = new Window({ width: 200, height: 200, title: "salama canvas decode" });
const surface = await getContext(window);

// Decoded before the frame begins. A swapchain texture belongs to its
// frame, and awaiting inside one lets the loop move past it: the draw then
// fails with `Destroyed texture used in a submit`.
const bitmap = await createImageBitmap(new Blob([PNG]));
check(bitmap.width === 4 && bitmap.height === 4, "the PNG decoded to its own size");

if (await window.nextFrame() === null) throw new Error("no frame");
const ctx = surface.begin(window.pixelWidth, window.pixelHeight);
ctx.drawImage(bitmap, 10, 10, 40, 40);
const pixel = ctx.getImageData(12, 12, 1, 1);
check(pixel.data[0]! > 200, "and the red channel came back off the device");
check(pixel.data[3] === 255, "opaque, as the file says");
surface.present();

console.log("canvas decode: ok");
window.close();
