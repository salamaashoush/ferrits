// Live RTX 5090 test for Wide-Gamut (display-p3) & HDR (float16) Canvas 2D
// and standard ImageData (`rgba-unorm8` + `rgba-float16`, `Uint8ClampedArray | Float16Array`).

import { strictEqual } from "node:assert";
import { OffscreenCanvas, ImageData, createImageBitmap } from "ferrits:canvas";
import {
  MediaStreamTrackProcessor,
  CanvasCaptureMediaStreamTrack,
  captureCanvasStream,
} from "ferrits:media";
import { VideoFrame } from "ferrits:webcodecs";

async function main(): Promise<void> {
  // 1. Float16 ImageData construction & direct TypedArray union indexing
  const f16Data = new ImageData(4, 4, { colorSpace: "display-p3", pixelFormat: "rgba-float16" });
  strictEqual(f16Data.width, 4);
  strictEqual(f16Data.height, 4);
  strictEqual(f16Data.colorSpace, "display-p3");
  strictEqual(f16Data.pixelFormat, "rgba-float16");
  strictEqual(f16Data.data instanceof Float16Array, true);
  // Write HDR (> 1.0) values directly through the `Uint8ClampedArray | Float16Array` union!
  for (let i = 0; i < 4 * 4; i++) {
    f16Data.data[i * 4] = 1.5;
    f16Data.data[i * 4 + 1] = 0.5;
    f16Data.data[i * 4 + 2] = 0.25;
    f16Data.data[i * 4 + 3] = 1.0;
  }
  f16Data.data[0] += 0.5; // 2.0 HDR peak at pixel (0, 0)
  strictEqual(f16Data.data[0], 2.0);

  // Mismatched typed array vs pixelFormat must throw InvalidStateError
  let mismatchThrew = false;
  try {
    new ImageData(new Float16Array(16), 2, 2, { pixelFormat: "rgba-unorm8" });
  } catch (e) {
    mismatchThrew = e instanceof DOMException && e.name === "InvalidStateError";
  }
  strictEqual(mismatchThrew, true);

  // 2. HDR Display-P3 float16 OffscreenCanvas: putImageData + getImageData preserves >1.0 HDR!
  const hdrCanvas = new OffscreenCanvas(8, 8);
  const hdrCtx = hdrCanvas.getContext("2d", {
    colorSpace: "display-p3",
    colorType: "float16",
    willReadFrequently: true,
  });
  strictEqual(hdrCtx !== null, true);
  const attrs = hdrCtx!.getContextAttributes();
  strictEqual(attrs.colorSpace, "display-p3");
  strictEqual(attrs.colorType, "float16");

  hdrCtx!.putImageData(f16Data, 0, 0);
  const readHdr = hdrCtx!.getImageData(0, 0, 4, 4);
  strictEqual(readHdr.colorSpace, "display-p3");
  strictEqual(readHdr.pixelFormat, "rgba-float16");
  strictEqual(readHdr.data instanceof Float16Array, true);
  strictEqual(Math.abs(readHdr.data[0]! - 2.0) < 0.02, true);
  strictEqual(Math.abs(readHdr.data[1]! - 0.5) < 0.02, true);
  strictEqual(Math.abs(readHdr.data[2]! - 0.25) < 0.02, true);
  strictEqual(Math.abs(readHdr.data[3]! - 1.0) < 0.02, true);

  // 3. GPU-backed Display-P3 float16 OffscreenCanvas + createImageBitmap(f16 ImageData)
  const gpuHdr = new OffscreenCanvas(8, 8);
  const gpuCtx = gpuHdr.getContext("2d", {
    colorSpace: "display-p3",
    colorType: "float16",
  })!;
  const bmp = await createImageBitmap(f16Data);
  strictEqual(bmp.width, 4);
  strictEqual(bmp.height, 4);
  gpuCtx.drawImage(bmp, 0, 0);
  bmp.close();

  const gpuRead = gpuCtx.getImageData(1, 1, 1, 1, { colorSpace: "display-p3", pixelFormat: "rgba-float16" });
  strictEqual(Math.abs(gpuRead.data[0]! - 1.5) < 0.05, true);
  strictEqual(Math.abs(gpuRead.data[1]! - 0.5) < 0.05, true);
  strictEqual(Math.abs(gpuRead.data[3]! - 1.0) < 0.05, true);

  // 4. Display-P3 -> sRGB conversion via getImageData(..., { colorSpace: "srgb" })
  const p3Canvas = new OffscreenCanvas(4, 4);
  const p3Ctx = p3Canvas.getContext("2d", { colorSpace: "display-p3" })!;
  const p3Red = new ImageData(new Uint8ClampedArray([
    255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
  ]), 2, 2, { colorSpace: "display-p3" });
  p3Ctx.putImageData(p3Red, 0, 0);
  const asSrgb = p3Ctx.getImageData(0, 0, 1, 1, { colorSpace: "srgb", pixelFormat: "rgba-unorm8" });
  strictEqual(asSrgb.colorSpace, "srgb");
  strictEqual(asSrgb.pixelFormat, "rgba-unorm8");
  strictEqual(asSrgb.data[0]! >= 250, true);
  strictEqual(asSrgb.data[3], 255);

  // 5. captureCanvasStream(OffscreenCanvas, 0) + requestFrame() -> MediaStreamTrackProcessor VideoFrame
  const capCanvas = new OffscreenCanvas(32, 24);
  const capCtx = capCanvas.getContext("2d", { willReadFrequently: true })!;
  capCtx.fillStyle = "rgb(40, 200, 120)";
  capCtx.fillRect(0, 0, 32, 24);
  const capStream = captureCanvasStream(capCanvas, 0);
  const capTrack = capStream.getVideoTracks()[0]!;
  strictEqual(capTrack instanceof CanvasCaptureMediaStreamTrack, true);
  const capProc = new MediaStreamTrackProcessor({ track: capTrack });
  const capReader = capProc.readable.getReader();
  if (capTrack instanceof CanvasCaptureMediaStreamTrack) {
    capTrack.requestFrame();
  }
  const capFrameRes = await capReader.read();
  strictEqual(capFrameRes.done, false);
  strictEqual(capFrameRes.value instanceof VideoFrame, true);
  const capFrame = capFrameRes.value as VideoFrame;
  strictEqual(capFrame.codedWidth, 32);
  strictEqual(capFrame.codedHeight, 24);
  capFrame.close();
  capTrack.stop();
  const capEnd = await capReader.read();
  strictEqual(capEnd.done, true);

  console.log("canvas hdr & display-p3: ok");
}

await main();
