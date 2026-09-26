// A VideoFrame and a canvas, both ways. A frame made from a canvas or an
// ImageBitmap holds the pixels as Chrome's software path reads them,
// premultiplied BGRA in sRGB; a frame drawn on a canvas, or made into an
// ImageBitmap, is the picture `copyTo` writes in RGBA, turned and mirrored
// as the frame says and scaled to the size it is shown at.

function digest(b: Uint8Array): string {
  let h = 2166136261;
  for (const x of b) h = Math.imul(h ^ x, 16777619) >>> 0;
  return h.toString(16);
}

function reds(ctx: OffscreenCanvasRenderingContext2D, w: number, h: number): string {
  const d = ctx.getImageData(0, 0, w, h).data;
  const rows: string[] = [];
  for (let y = 0; y < h; y++) {
    const r: string[] = [];
    for (let x = 0; x < w; x++) r.push(String(d[(y * w + x) * 4]));
    rows.push(r.join(" "));
  }
  return rows.join(" / ");
}

const canvas = new OffscreenCanvas(5, 3);
const ctx = canvas.getContext("2d")!;
ctx.fillStyle = "rgba(200, 100, 50, 0.5)";
ctx.fillRect(0, 0, 5, 3);
ctx.fillStyle = "#0f0";
ctx.fillRect(1, 1, 2, 1);
const frame = new VideoFrame(canvas, { timestamp: 10 });
console.log(frame.format, frame.codedWidth, frame.codedHeight, frame.displayWidth, frame.timestamp, frame.duration, JSON.stringify(frame.colorSpace));
const own = new Uint8Array(frame.allocationSize());
console.log(JSON.stringify(await frame.copyTo(own)), Array.from(own.slice(0, 8)).join(","), digest(own));
const rgba = new Uint8Array(frame.allocationSize({ format: "RGBA" }));
await frame.copyTo(rgba, { format: "RGBA" });
console.log(Array.from(rgba.slice(0, 8)).join(","), digest(rgba));
console.log(new VideoFrame(canvas, { timestamp: 0, alpha: "discard" }).format);
const bitmap = await createImageBitmap(canvas);
const fromBitmap = new VideoFrame(bitmap, { timestamp: 5, duration: 7 });
console.log(fromBitmap.format, fromBitmap.codedWidth, fromBitmap.timestamp, fromBitmap.duration);
const cropped = new VideoFrame(canvas, { timestamp: 1, visibleRect: { x: 1, y: 1, width: 2, height: 2 }, displayWidth: 4, displayHeight: 4, rotation: 180, flip: true });
console.log(cropped.format, JSON.stringify(cropped.visibleRect), cropped.displayWidth, cropped.displayHeight, cropped.rotation, cropped.flip);

const out = new OffscreenCanvas(5, 3);
const octx = out.getContext("2d")!;
octx.drawImage(frame, 0, 0);
console.log("drawn", digest(new Uint8Array(octx.getImageData(0, 0, 5, 3).data.buffer)));

const w = 6, h = 4;
const planes = new Uint8Array(w * h * 3 / 2);
for (let i = 0; i < planes.length; i++) planes[i] = (i * 37 + 11) & 255;
const yuv = new VideoFrame(planes, { format: "I420", codedWidth: w, codedHeight: h, timestamp: 0 });
const yuvRGBA = new Uint8Array(yuv.allocationSize({ format: "RGBA" }));
await yuv.copyTo(yuvRGBA, { format: "RGBA" });
const yc = new OffscreenCanvas(w, h).getContext("2d")!;
yc.drawImage(yuv, 0, 0);
console.log("i420", digest(yuvRGBA), digest(new Uint8Array(yc.getImageData(0, 0, w, h).data.buffer)));
const yuvBitmap = await createImageBitmap(yuv);
yc.clearRect(0, 0, w, h);
yc.drawImage(yuvBitmap, 0, 0);
console.log("i420 bitmap", yuvBitmap.width, yuvBitmap.height, digest(new Uint8Array(yc.getImageData(0, 0, w, h).data.buffer)));

const px = new Uint8Array(3 * 2 * 4);
for (let i = 0; i < 6; i++) { px[i * 4] = (i + 1) * 10; px[i * 4 + 3] = 255; }
for (const rotation of [0, 90, 180, 270]) {
  for (const flip of [false, true]) {
    const turned = new VideoFrame(px, { format: "RGBA", codedWidth: 3, codedHeight: 2, timestamp: 0, rotation, flip });
    const tc = new OffscreenCanvas(turned.displayWidth, turned.displayHeight).getContext("2d")!;
    tc.drawImage(turned, 0, 0);
    console.log(`turned ${rotation} ${flip}`, turned.displayWidth, turned.displayHeight, "|", reds(tc, turned.displayWidth, turned.displayHeight));
  }
}
const wide = new Uint8Array(4 * 2 * 4);
for (let i = 0; i < wide.length; i++) wide[i] = i % 4 === 3 ? 255 : (i * 29 + 3) & 255;
const shown = new VideoFrame(wide, { format: "RGBA", codedWidth: 4, codedHeight: 2, timestamp: 0, displayWidth: 8, displayHeight: 2 });
const sc = new OffscreenCanvas(8, 2).getContext("2d")!;
sc.drawImage(shown, 0, 0);
console.log("shown", reds(sc, 8, 2));
sc.clearRect(0, 0, 8, 2);
sc.drawImage(shown, 2, 0, 2, 2, 0, 0, 2, 2);
console.log("shown part", reds(sc, 2, 2));
const shownBitmap = await createImageBitmap(shown);
console.log("shown bitmap", shownBitmap.width, shownBitmap.height);

const closed = new VideoFrame(wide, { format: "RGBA", codedWidth: 4, codedHeight: 2, timestamp: 0 });
closed.close();
try { sc.drawImage(closed, 0, 0); } catch (e) { console.log((e as Error).name, (e as Error).message); }
try { await createImageBitmap(closed); } catch (e) { console.log((e as Error).name, (e as Error).message); }
try { new VideoFrame(new OffscreenCanvas(0, 3), { timestamp: 0 }); } catch (e) { console.log((e as Error).name, (e as Error).message); }
try { new VideoFrame(canvas, {} as VideoFrameInit); } catch (e) { console.log((e as Error).name, (e as Error).message); }
const gone = await createImageBitmap(canvas);
gone.close();
try { new VideoFrame(gone, { timestamp: 0 }); } catch (e) { console.log((e as Error).name, (e as Error).message); }
try { new VideoFrame(canvas, { timestamp: 0, visibleRect: { x: 0, y: 0, width: 9, height: 1 } }); } catch (e) { console.log((e as Error).name, (e as Error).message); }
