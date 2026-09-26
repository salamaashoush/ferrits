// `VideoFrame` and `VideoColorSpace`: what a frame made from bytes holds, the
// rectangles and sizes it reports, how a rotation is snapped and added, what
// `copyTo` lays out, what a transfer wraps, and what each refuses, all as a
// page answers them.

async function tryAsync(label: string, f: () => Promise<string>): Promise<void> {
  try { const r = await f(); console.log(label, "ok", r); } catch (e) { const err = e as Error; console.log(label, err.name, err.message); }
}
function tryIt(label: string, f: () => void): void {
  try { f(); console.log(label, "ok"); } catch (e) { const err = e as Error; console.log(label, err.name, err.message); }
}
function rect(r: DOMRectReadOnly | null): string { return r === null ? "null" : `${r.x},${r.y},${r.width}x${r.height}`; }
function show(label: string, f: VideoFrame): void {
  console.log(label, f.format, f.codedWidth, f.codedHeight, rect(f.codedRect), rect(f.visibleRect), f.displayWidth, f.displayHeight,
    f.timestamp, f.duration, f.rotation, f.flip, JSON.stringify(f.colorSpace.toJSON()), JSON.stringify(f.metadata()));
}
const data = new Uint8Array(4 * 4 + 2 * 2 * 2 + 64);
for (let i = 0; i < data.length; i++) data[i] = i;
const a = new VideoFrame(data, { format: "I420", codedWidth: 4, codedHeight: 4, timestamp: 100 });
show("a", a);
console.log("size", a.allocationSize());
const out = new Uint8Array(a.allocationSize());
const layout = await a.copyTo(out);
console.log("layout", JSON.stringify(layout), Array.from(out).join(","));
const b = new VideoFrame(data, { format: "I420", codedWidth: 6, codedHeight: 4, timestamp: 1, visibleRect: { x: 2, y: 0, width: 4, height: 2 }, duration: 33, displayWidth: 8, displayHeight: 3 });
show("b", b);
console.log("b size", b.allocationSize());
const bo = new Uint8Array(b.allocationSize());
console.log("b layout", JSON.stringify(await b.copyTo(bo)), Array.from(bo).join(","));
const c = new VideoFrame(data, { format: "I420", codedWidth: 5, codedHeight: 3, timestamp: 1 });
show("c odd", c);
const d = new VideoFrame(data.slice(0, 32), { format: "RGBA", codedWidth: 2, codedHeight: 4, timestamp: 7, rotation: 90, flip: true });
show("d", d);
const n = new VideoFrame(data, { format: "NV12", codedWidth: 4, codedHeight: 2, timestamp: 7, colorSpace: { primaries: "bt709", transfer: "bt709", matrix: "bt709", fullRange: false } });
show("n", n);
console.log("n size", n.allocationSize(), n.allocationSize({ rect: { x: 2, y: 0, width: 2, height: 2 } }));
const no = new Uint8Array(64);
console.log("n layout", JSON.stringify(await n.copyTo(no, { layout: [{ offset: 10, stride: 8 }, { offset: 40, stride: 6 }] })));
tryIt("zero width", () => new VideoFrame(data, { format: "I420", codedWidth: 0, codedHeight: 4, timestamp: 0 }));
tryIt("small data", () => new VideoFrame(new Uint8Array(10), { format: "I420", codedWidth: 4, codedHeight: 4, timestamp: 0 }));
tryIt("odd rect", () => new VideoFrame(data, { format: "I420", codedWidth: 4, codedHeight: 4, timestamp: 0, visibleRect: { x: 1, y: 0, width: 2, height: 2 } }));
tryIt("rect outside", () => new VideoFrame(data, { format: "I420", codedWidth: 4, codedHeight: 4, timestamp: 0, visibleRect: { x: 2, y: 0, width: 4, height: 2 } }));
tryIt("bad layout", () => new VideoFrame(data, { format: "I420", codedWidth: 4, codedHeight: 4, timestamp: 0, layout: [{ offset: 0, stride: 2 }, { offset: 16, stride: 2 }, { offset: 20, stride: 2 }] }));
tryIt("rotation", () => show("rot45", new VideoFrame(data, { format: "I420", codedWidth: 4, codedHeight: 4, timestamp: 0, rotation: 45 })));
tryIt("rotation 270", () => show("rot270", new VideoFrame(data, { format: "I420", codedWidth: 4, codedHeight: 2, timestamp: 0, rotation: -90 })));
const e = a.clone();
a.close();
console.log("closed", a.format, a.codedWidth, a.codedHeight, rect(a.codedRect), rect(a.visibleRect), a.displayWidth, a.displayHeight, a.timestamp, a.duration, a.rotation, a.flip);
tryIt("closed colorSpace", () => console.log(JSON.stringify(a.colorSpace.toJSON())));
tryIt("closed metadata", () => console.log(JSON.stringify(a.metadata())));
show("clone", e);
tryIt("closed size", () => a.allocationSize());
tryIt("closed clone", () => a.clone());
await a.copyTo(new Uint8Array(100)).then(() => console.log("copied"), (err: Error) => console.log("closed copy", err.name, err.message));

{
const cs = new VideoColorSpace();
console.log("empty", JSON.stringify(cs.toJSON()), cs.primaries, cs.transfer, cs.matrix, cs.fullRange);
const cs2 = new VideoColorSpace({ primaries: "bt2020", fullRange: true });
console.log("partial", JSON.stringify(cs2.toJSON()));
const cs3 = new VideoColorSpace({ primaries: null, transfer: "pq", matrix: "rgb", fullRange: false });
console.log("nulls", JSON.stringify(cs3), cs3.transfer);
const data = new Uint8Array(4096);
for (let i = 0; i < data.length; i++) data[i] = (i * 7) & 255;
const base: VideoFrameBufferInit = { format: "I420", codedWidth: 8, codedHeight: 4, timestamp: 10 };
for (const c of [{ primaries: "bt2020" }, { matrix: "smpte170m" }, { fullRange: true }, { primaries: "bt709", transfer: "linear", matrix: "rgb", fullRange: true },
  { primaries: "smpte432", transfer: "iec61966-2-1", matrix: "rgb", fullRange: true }, { primaries: "bt709", transfer: "pq", matrix: "bt2020-ncl", fullRange: false }] as VideoColorSpaceInit[]) {
  tryIt("cs " + JSON.stringify(c), () => show("  frame", new VideoFrame(data, { ...base, colorSpace: c })));
}
for (const r of [180, -180, 360, 135, 225, -45, 44.9, 1e10, NaN, Infinity]) {
  tryIt("rotation " + r, () => show("  rot", new VideoFrame(data, { ...base, rotation: r })));
}
tryIt("ts 1.7", () => show("  ts", new VideoFrame(data, { ...base, timestamp: 1.7 })));
tryIt("ts -5.5", () => show("  ts", new VideoFrame(data, { ...base, timestamp: -5.5 })));
tryIt("dur -1", () => new VideoFrame(data, { ...base, duration: -1 }));
tryIt("dur 2.9", () => show("  dur", new VideoFrame(data, { ...base, duration: 2.9 })));
tryIt("display w only", () => new VideoFrame(data, { ...base, displayWidth: 4 }));
tryIt("display 0", () => new VideoFrame(data, { ...base, displayWidth: 0, displayHeight: 3 }));
tryIt("visible zero", () => new VideoFrame(data, { ...base, visibleRect: { x: 0, y: 0, width: 0, height: 2 } }));
tryIt("visible neg", () => new VideoFrame(data, { ...base, visibleRect: { x: -2, y: 0, width: 2, height: 2 } }));
tryIt("visible nan", () => new VideoFrame(data, { ...base, visibleRect: { x: NaN, y: 0, width: 2, height: 2 } }));
tryIt("visible frac", () => show("  frac", new VideoFrame(data, { ...base, visibleRect: { x: 2.9, y: 0.5, width: 4.9, height: 2.2 } })));
tryIt("layout count", () => new VideoFrame(data, { ...base, layout: [{ offset: 0, stride: 8 }] }));
tryIt("layout overlap", () => new VideoFrame(data, { ...base, layout: [{ offset: 0, stride: 8 }, { offset: 16, stride: 4 }, { offset: 40, stride: 4 }] }));
tryIt("layout ok", () => show("  lay", new VideoFrame(data, { ...base, layout: [{ offset: 100, stride: 10 }, { offset: 0, stride: 4 }, { offset: 50, stride: 5 }] })));
tryIt("I420AP12", () => show("  ap12", new VideoFrame(data, { ...base, format: "I420AP12" as VideoPixelFormat })));
tryIt("I444AP10", () => show("  ap10", new VideoFrame(new Uint16Array(8 * 4 * 4), { ...base, format: "I444AP10" })));
tryIt("bogus", () => new VideoFrame(data, { ...base, format: "YUY2" as VideoPixelFormat }));
// Transferred: wraps, coded stays.
const owned = new Uint8Array(8 * 4 * 3 / 2);
for (let i = 0; i < owned.length; i++) owned[i] = i;
const t = new VideoFrame(owned, { ...base, visibleRect: { x: 2, y: 0, width: 4, height: 2 }, transfer: [owned.buffer] });
show("transferred", t);
console.log("detached", owned.byteLength);
await tryAsync("t copy", async () => { const o = new Uint8Array(t.allocationSize()); const l = await t.copyTo(o); return "[" + JSON.stringify(l) + "," + JSON.stringify(Array.from(o)) + "]"; });
await tryAsync("t copy rect", async () => { const opts = { rect: { x: 0, y: 2, width: 8, height: 2 } }; const o = new Uint8Array(t.allocationSize(opts)); const l = await t.copyTo(o, opts); return "[" + JSON.stringify(l) + "," + JSON.stringify(Array.from(o)) + "]"; });
await tryAsync("t copy rgba", async () => { const opts: VideoFrameCopyToOptions = { format: "RGBA" }; const o = new Uint8Array(t.allocationSize(opts)); const l = await t.copyTo(o, opts); return "[" + JSON.stringify(l) + "," + o.length + "]"; });
await tryAsync("copy i444", async () => JSON.stringify(await t.copyTo(new Uint8Array(1000), { format: "I444" })));
await tryAsync("copy small", async () => JSON.stringify(await t.copyTo(new Uint8Array(3))));
await tryAsync("copy odd rect", async () => JSON.stringify(await t.copyTo(new Uint8Array(100), { rect: { x: 1, y: 0, width: 2, height: 2 } })));
await tryAsync("copy cs rec2020", async () => JSON.stringify(await t.copyTo(new Uint8Array(1000), { format: "RGBA", colorSpace: "rec2020" as PredefinedColorSpace })));
await tryAsync("copy cs no format", async () => JSON.stringify(await t.copyTo(new Uint8Array(1000), { colorSpace: "display-p3" })));
tryIt("alloc rgba", () => console.log(t.allocationSize({ format: "RGBA" }), t.allocationSize({ format: "BGRX", rect: { x: 0, y: 0, width: 2, height: 2 } })));
// From another frame.
const src = new VideoFrame(data, { ...base, duration: 40, colorSpace: { primaries: "bt470bg", transfer: "smpte170m", matrix: "bt470bg", fullRange: false } });
show("src", src);
show("wrap", new VideoFrame(src));
show("wrap ts", new VideoFrame(src, { timestamp: 99, duration: 5 }));
show("wrap rect", new VideoFrame(src, { visibleRect: { x: 2, y: 2, width: 4, height: 2 } }));
show("wrap disp", new VideoFrame(src, { displayWidth: 3, displayHeight: 7, rotation: 90, flip: true }));
const rotated = new VideoFrame(src, { rotation: 90 });
show("rot twice", new VideoFrame(rotated, { rotation: 90, flip: true }));
show("rot flip", new VideoFrame(new VideoFrame(src, { flip: true }), { rotation: 90 }));
const rgbaData = new Uint8Array(8 * 4 * 4).fill(200);
const rgbaFrame = new VideoFrame(rgbaData, { format: "RGBA", codedWidth: 8, codedHeight: 4, timestamp: 0 });
show("alpha discard", new VideoFrame(rgbaFrame, { alpha: "discard" }));
show("alpha keep", new VideoFrame(rgbaFrame, { alpha: "keep" }));
const a420 = new VideoFrame(data, { ...base, format: "I420A" });
show("i420a discard", new VideoFrame(a420, { alpha: "discard" }));
const closed = src.clone(); closed.close();
tryIt("wrap closed", () => new VideoFrame(closed));
tryIt("metadata", () => console.log(JSON.stringify(new VideoFrame(data, { ...base, metadata: {} }).metadata())));
}
console.log("video_frame: ok");
