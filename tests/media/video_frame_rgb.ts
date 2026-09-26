// `VideoFrame.copyTo` into the four RGB formats, which is where a page's
// numbers come from libyuv and Skia rather than the standard: every YUV
// format at a width that takes libyuv's vector rows and their remainder,
// in each colour space the frame can carry, into sRGB and Display P3, and
// the RGB formats' premultiplied round trip. Byte for byte against the page.

// FNV-1a over the bytes, kept to 32 bits at every step.
function digest(bytes: Uint8Array): string {
  let h = 2166136261;
  for (let i = 0; i < bytes.length; i++) h = Math.imul(h ^ bytes[i]!, 16777619) >>> 0;
  return h.toString(16).padStart(8, "0");
}

function noise(length: number, seed: number, max: number): number[] {
  const out: number[] = [];
  let s = seed;
  for (let i = 0; i < length; i++) {
    s = (Math.imul(s, 1103515245) + 12345) >>> 0;
    out.push((s >>> 8) % (max + 1));
  }
  return out;
}

const W = 40, H = 6;

// The planes of `format` at W by H, tightly packed, filled with noise at the
// format's depth.
function planes(format: VideoPixelFormat, seed: number): Uint8Array {
  const depth = format.includes("P10") ? 10 : format.includes("P12") ? 12 : 8;
  const chromaW = format.startsWith("I444") ? W : W / 2;
  const chromaH = format.startsWith("I420") ? H / 2 : H;
  const alpha = format.includes("A");
  const samples = W * H + 2 * chromaW * chromaH + (alpha ? W * H : 0);
  const values = noise(samples, seed, (1 << depth) - 1);
  if (depth === 8) return new Uint8Array(values);
  return new Uint8Array(new Uint16Array(values).buffer);
}

async function show(label: string, frame: VideoFrame, format: VideoPixelFormat, target?: PredefinedColorSpace,
    rect?: DOMRectInit): Promise<void> {
  const options: VideoFrameCopyToOptions = { format };
  if (target !== undefined) options.colorSpace = target;
  if (rect !== undefined) options.rect = rect;
  const out = new Uint8Array(frame.allocationSize(options));
  const layout = await frame.copyTo(out, options);
  console.log(label, format, target ?? "-", layout[0]!.stride, digest(out), Array.from(out.subarray(0, 8)).join(","));
}

const YUV: VideoPixelFormat[] = [
  "I420", "I420P10", "I420P12", "I420A", "I420AP10",
  "I422", "I422P10", "I422P12", "I422A", "I422AP10",
  "I444", "I444P10", "I444P12", "I444A", "I444AP10",
];

for (let i = 0; i < YUV.length; i++) {
  const format = YUV[i]!;
  const frame = new VideoFrame(planes(format, i + 1), { format, codedWidth: W, codedHeight: H, timestamp: 0 });
  await show(format, frame, "RGBA");
  await show(format, frame, "BGRX");
  frame.close();
}

{
  const nv12 = new Uint8Array(noise(W * H * 3 / 2, 99, 255));
  const frame = new VideoFrame(nv12, { format: "NV12", codedWidth: W, codedHeight: H, timestamp: 0 });
  await show("NV12", frame, "RGBA");
  await show("NV12", frame, "BGRA");
}

// A colour space the frame names picks libyuv's matrix, and one whose RGB
// space is not sRGB is drawn through Skia's conversion to the target.
const spaces: [string, VideoColorSpaceInit][] = [
  ["bt709", { primaries: "bt709", transfer: "bt709", matrix: "bt709", fullRange: false }],
  ["bt709 full", { primaries: "bt709", transfer: "bt709", matrix: "bt709", fullRange: true }],
  ["bt601", { primaries: "smpte170m", transfer: "smpte170m", matrix: "smpte170m", fullRange: false }],
  ["bt601 full", { primaries: "smpte170m", transfer: "smpte170m", matrix: "smpte170m", fullRange: true }],
  ["bt470bg", { primaries: "bt470bg", transfer: "smpte170m", matrix: "bt470bg", fullRange: false }],
  ["bt2020", { primaries: "bt2020", transfer: "bt709", matrix: "bt2020-ncl", fullRange: false }],
  ["bt2020 full", { primaries: "bt2020", transfer: "bt709", matrix: "bt2020-ncl", fullRange: true }],
  ["linear", { primaries: "bt709", transfer: "linear", matrix: "bt709", fullRange: false }],
  ["p3", { primaries: "smpte432", transfer: "iec61966-2-1", matrix: "bt709", fullRange: false }],
  ["srgb transfer", { primaries: "bt709", transfer: "iec61966-2-1", matrix: "bt709", fullRange: true }],
  ["partial", { primaries: "bt2020", matrix: "bt709" }],
];
const base = planes("I420", 7);
for (const [name, space] of spaces) {
  const frame = new VideoFrame(base, { format: "I420", codedWidth: W, codedHeight: H, timestamp: 0, colorSpace: space });
  await show(name, frame, "RGBA");
  await show(name, frame, "BGRA", "display-p3");
  frame.close();
}

// A rectangle aligned only for RGB, whose corner Chrome rounds down to the
// chroma's sampling for every plane, and a visible rectangle a copy starts
// from.
{
  const frame = new VideoFrame(base, { format: "I420", codedWidth: W, codedHeight: H, timestamp: 0 });
  await show("odd rect", frame, "RGBA", undefined, { x: 3, y: 1, width: 17, height: 3 });
  const cropped = new VideoFrame(frame, { visibleRect: { x: 4, y: 2, width: 20, height: 4 } });
  await show("cropped", cropped, "BGRA");
  await show("cropped p3", cropped, "RGBA", "display-p3");
}

// The RGB formats: a copy to the same format is the bytes, and any other is
// premultiplied into Skia's order and drawn back out unpremultiplied.
{
  const px = new Uint8Array(noise(W * H * 4, 11, 255));
  for (let i = 0; i < 8; i++) px[i * 4 + 3] = [0, 1, 2, 128, 254, 255, 7, 64][i]!;
  for (const src of ["RGBA", "RGBX", "BGRA", "BGRX"] as VideoPixelFormat[]) {
    const frame = new VideoFrame(px, { format: src, codedWidth: W, codedHeight: H, timestamp: 0 });
    for (const dst of ["RGBA", "RGBX", "BGRA", "BGRX"] as VideoPixelFormat[]) await show(src, frame, dst);
    await show(src, frame, "RGBA", "display-p3");
    await show(src, frame, "BGRX", "display-p3");
  }
}
console.log("video_frame_rgb: ok");
