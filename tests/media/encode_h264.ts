// H.264 through OpenH264 as a page encodes it, every chunk and every decoder
// description compared byte for byte: the profiles a codec string names and
// the constraint flags that lower one, the refusals for the others, the
// length-prefixed stream and Annex B, a frame OpenH264 scales down itself and
// ones converted first, rate control on and off, temporal layers, screen
// content, a colour space that changes mid stream, and a second configure.
// A frame large enough for two threads is cut into two slices that OpenH264
// balances by how long each took, which Chrome leaves on, so its bytes differ
// from one run to the next in a page as well; that case is held to what it
// says about each chunk and not to the chunk.

function digest(bytes: Uint8Array): string {
  let h = 2166136261;
  for (let i = 0; i < bytes.length; i++) h = Math.imul(h ^ bytes[i]!, 16777619) >>> 0;
  return h.toString(16).padStart(8, "0");
}

function frame(format: VideoPixelFormat, w: number, h: number, t: number, extra: VideoFrameBufferInit | null = null): VideoFrame {
  const probe = new VideoFrame(new Uint8Array(4 * w * h * 2 + 64), { format, codedWidth: w, codedHeight: h, timestamp: 0 });
  const size = probe.allocationSize();
  probe.close();
  const data = new Uint8Array(size);
  const wide = format.includes("P10");
  for (let i = 0; i < size; i++) {
    const v = (i * 7 + (i >> 5) * 3 + t * 11) & 255;
    data[i] = wide && (i & 1) === 1 ? v & 3 : v;
  }
  const init: VideoFrameBufferInit = { format, codedWidth: w, codedHeight: h, timestamp: t * 40000 };
  if (extra !== null) {
    if (extra.colorSpace !== undefined) init.colorSpace = extra.colorSpace;
    if (extra.visibleRect !== undefined) init.visibleRect = extra.visibleRect;
    if (extra.rotation !== undefined) init.rotation = extra.rotation;
  }
  return new VideoFrame(data, init);
}

async function run(label: string, config: VideoEncoderConfig, frames: VideoFrame[], opts: VideoEncoderEncodeOptions[] = [],
    exact = true): Promise<void> {
  const lines: string[] = [];
  const encoder = new VideoEncoder({
    output: (chunk: EncodedVideoChunk, meta?: EncodedVideoChunkMetadata) => {
      const bytes = new Uint8Array(chunk.byteLength);
      chunk.copyTo(bytes);
      const d = meta?.decoderConfig?.description;
      const described = d === undefined ? "-" : digest(new Uint8Array(d as ArrayBuffer));
      const body = exact ? `${chunk.byteLength} ${digest(bytes)}` : "sliced";
      lines.push(`${label} ${chunk.type} ${chunk.timestamp} ${chunk.duration} ${body} ${described} ${JSON.stringify(meta)}`);
    },
    error: (e: DOMException) => { lines.push(`${label} error ${e.name}: ${e.message}`); },
  });
  try {
    encoder.configure(config);
  } catch (e) {
    const err = e as Error;
    lines.push(`${label} configure threw ${err.name}: ${err.message}`);
  }
  for (let i = 0; i < frames.length; i++) {
    try {
      encoder.encode(frames[i]!, opts[i] ?? {});
    } catch (e) {
      const err = e as Error;
      lines.push(`${label} encode threw ${err.name}: ${err.message}`);
    }
    frames[i]!.close();
  }
  if (encoder.state === "configured") {
    await encoder.flush().catch((e: DOMException) => { lines.push(`${label} flush ${e.name}: ${e.message}`); });
  }
  lines.push(`${label} state ${encoder.state}`);
  for (const l of lines) console.log(l);
}

function many(format: VideoPixelFormat, w: number, h: number, n: number): VideoFrame[] {
  const out: VideoFrame[] = [];
  for (let i = 0; i < n; i++) out.push(frame(format, w, h, i));
  return out;
}

const BASE = "avc1.42001E";

await run("baseline", { codec: BASE, width: 64, height: 48 }, many("I420", 64, 48, 3));
await run("annexb", { codec: BASE, width: 64, height: 48, avc: { format: "annexb" } }, many("I420", 64, 48, 3));
await run("main", { codec: "avc1.4D001E", width: 64, height: 48 }, many("I420", 64, 48, 3));
await run("high", { codec: "avc1.64001F", width: 64, height: 48 }, many("I420", 64, 48, 3));
await run("constrained", { codec: "avc1.42E01E", width: 64, height: 48 }, many("I420", 64, 48, 2));
await run("extended-as-baseline", { codec: "avc1.58A01E", width: 64, height: 48 }, many("I420", 64, 48, 2));
await run("high-as-main", { codec: "avc1.64401F", width: 64, height: 48 }, many("I420", 64, 48, 2));
await run("high10", { codec: "avc1.6E001F", width: 64, height: 48 }, many("I420", 64, 48, 1));
await run("high444", { codec: "avc1.F4001F", width: 64, height: 48 }, many("I420", 64, 48, 1));
await run("quantizer", { codec: BASE, width: 64, height: 48, bitrateMode: "quantizer" }, many("I420", 64, 48, 1));
await run("small", { codec: BASE, width: 14, height: 14 }, many("I420", 14, 14, 1));
await run("odd", { codec: BASE, width: 33, height: 17 }, many("I420", 33, 17, 1));
await run("level", { codec: "avc1.42000A", width: 640, height: 480 }, many("I420", 640, 480, 1));
await run("wide", { codec: "avc1.42003D", width: 17000, height: 16 }, many("I420", 16, 16, 1));
await run("shrunk", { codec: BASE, width: 32, height: 24 }, many("I420", 64, 48, 3));
await run("reshaped", { codec: BASE, width: 32, height: 32 }, many("I420", 64, 48, 2));
await run("grown", { codec: BASE, width: 64, height: 48 }, many("I420", 32, 24, 2));
await run("rgba", { codec: BASE, width: 32, height: 24 }, many("RGBA", 32, 24, 2));
await run("nv12", { codec: BASE, width: 32, height: 24 }, many("NV12", 32, 24, 2));
await run("i444", { codec: "avc1.64001F", width: 32, height: 24 }, many("I444", 32, 24, 2));
await run("p10", { codec: BASE, width: 32, height: 24 }, many("I420P10", 32, 24, 2));
await run("i420a", { codec: BASE, width: 32, height: 24 }, many("I420A", 32, 24, 2));
await run("vbr", { codec: BASE, width: 64, height: 48, bitrate: 200000, framerate: 25 }, many("I420", 64, 48, 4));
await run("cbr", { codec: "avc1.4D001E", width: 64, height: 48, bitrate: 100000, bitrateMode: "constant" }, many("I420", 64, 48, 4));
await run("default-rate", { codec: BASE, width: 64, height: 48, bitrateMode: "variable" }, many("I420", 64, 48, 2));
await run("l1t2", { codec: BASE, width: 64, height: 48, scalabilityMode: "L1T2" }, many("I420", 64, 48, 4));
await run("l1t3", { codec: BASE, width: 64, height: 48, scalabilityMode: "L1T3", bitrate: 300000 }, many("I420", 64, 48, 6));
await run("screen", { codec: BASE, width: 64, height: 48, contentHint: "text" }, many("I420", 64, 48, 3));
await run("screen-l1t3", { codec: BASE, width: 64, height: 48, contentHint: "detail", scalabilityMode: "L1T3" }, many("I420", 64, 48, 4));
await run("rt", { codec: BASE, width: 64, height: 48, latencyMode: "realtime", framerate: 60 }, many("I420", 64, 48, 3));
await run("keys", { codec: BASE, width: 64, height: 48 }, many("I420", 64, 48, 5), [{}, {}, { keyFrame: true }, {}, {}]);
await run("display", { codec: BASE, width: 64, height: 48, displayWidth: 128, displayHeight: 48 }, many("I420", 64, 48, 1));
const colors: VideoFrame[] = [
  frame("I420", 64, 48, 0, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "smpte170m", transfer: "smpte170m", matrix: "smpte170m", fullRange: false } }),
  frame("I420", 64, 48, 1, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "smpte170m", transfer: "smpte170m", matrix: "smpte170m", fullRange: false } }),
  frame("I420", 64, 48, 2, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "bt709", transfer: "bt709", matrix: "bt709", fullRange: true } }),
  frame("I420", 64, 48, 3, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "bt709" } }),
];
await run("colors", { codec: BASE, width: 64, height: 48 }, colors);
await run("vga", { codec: "avc1.42001F", width: 640, height: 480 }, many("I420", 640, 480, 3), [], false);

// A second configure with the same codec, profile and format changes the
// encoder's options, and one with the other bitstream format makes it again.
const changed: string[] = [];
const encoder = new VideoEncoder({
  output: (chunk: EncodedVideoChunk, meta?: EncodedVideoChunkMetadata) => {
    const bytes = new Uint8Array(chunk.byteLength);
    chunk.copyTo(bytes);
    const d = meta?.decoderConfig?.description;
    const described = d === undefined ? "-" : digest(new Uint8Array(d as ArrayBuffer));
    changed.push(`change ${chunk.type} ${chunk.timestamp} ${chunk.byteLength} ${digest(bytes)} ${described} ${JSON.stringify(meta)}`);
  },
  error: (e: DOMException) => { changed.push(`change error ${e.name}: ${e.message}`); },
});
encoder.configure({ codec: BASE, width: 64, height: 48 });
for (const f of many("I420", 64, 48, 2)) { encoder.encode(f); f.close(); }
await encoder.flush();
encoder.configure({ codec: BASE, width: 32, height: 24, bitrate: 100000 });
for (const f of many("I420", 32, 24, 2)) { encoder.encode(f); f.close(); }
await encoder.flush();
encoder.configure({ codec: BASE, width: 32, height: 24, avc: { format: "annexb" } });
for (const f of many("I420", 32, 24, 2)) { encoder.encode(f); f.close(); }
await encoder.flush();
changed.push(`change state ${encoder.state}`);
encoder.close();
for (const l of changed) console.log(l);
console.log("encode_h264: ok");
