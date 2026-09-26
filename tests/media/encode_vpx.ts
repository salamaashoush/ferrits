// VP8 and VP9 through libvpx as a page encodes them, every chunk compared
// byte for byte: odd sizes, a scale on the way in, RGB and NV12 converted,
// VP9's four profiles fed eight and ten bit frames, temporal layers, the
// per-frame quantizer, screen content, a colour space that changes mid
// stream, a turned frame and a cropped one.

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

async function run(label: string, config: VideoEncoderConfig, frames: VideoFrame[], opts: VideoEncoderEncodeOptions[] = []): Promise<void> {
  const lines: string[] = [];
  const encoder = new VideoEncoder({
    output: (chunk: EncodedVideoChunk, meta?: EncodedVideoChunkMetadata) => {
      const bytes = new Uint8Array(chunk.byteLength);
      chunk.copyTo(bytes);
      lines.push(`${label} ${chunk.type} ${chunk.timestamp} ${chunk.duration} ${chunk.byteLength} ${digest(bytes)} ${JSON.stringify(meta)}`);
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

await run("odd", { codec: "vp8", width: 33, height: 17 }, many("I420", 33, 17, 3));
await run("scaled", { codec: "vp09.00.10.08", width: 40, height: 30 }, many("I420", 64, 48, 3));
await run("rgba", { codec: "vp8", width: 32, height: 24 }, many("RGBA", 32, 24, 3));
await run("bgrx-scaled", { codec: "vp09.00.10.08", width: 24, height: 18 }, many("BGRX", 32, 24, 3));
await run("nv12", { codec: "vp09.00.10.08", width: 32, height: 24 }, many("NV12", 32, 24, 3));
await run("nv12-scaled", { codec: "vp8", width: 16, height: 16 }, many("NV12", 32, 24, 2));
await run("i444-p0", { codec: "vp09.00.10.08", width: 32, height: 24 }, many("I444", 32, 24, 2));
await run("i444-p1", { codec: "vp09.01.10.08.03", width: 32, height: 24 }, many("I444", 32, 24, 2));
await run("i420-p1", { codec: "vp09.01.10.08.03", width: 32, height: 24 }, many("I420", 32, 24, 2));
await run("p1-no444", { codec: "vp09.01.10.08", width: 32, height: 24 }, many("I420", 32, 24, 1));
await run("p2", { codec: "vp09.02.10.10", width: 32, height: 24 }, many("I420P10", 32, 24, 2));
await run("p2-8bit", { codec: "vp09.02.10.10", width: 32, height: 24 }, many("I420", 32, 24, 2));
await run("p3", { codec: "vp09.03.10.10.03", width: 32, height: 24 }, many("I444P10", 32, 24, 2));
await run("p10-to-p0", { codec: "vp09.00.10.08", width: 32, height: 24 }, many("I420P10", 32, 24, 2));
await run("i444p10-to-p0", { codec: "vp09.00.10.08", width: 32, height: 24 }, many("I444P10", 32, 24, 2));
await run("i422", { codec: "vp8", width: 32, height: 24 }, many("I422", 32, 24, 1));
await run("i420a", { codec: "vp8", width: 32, height: 24 }, many("I420A", 32, 24, 2));
await run("quantizer", { codec: "vp09.00.10.08", width: 32, height: 24, bitrateMode: "quantizer" }, many("I420", 32, 24, 3),
  [{ vp9: { quantizer: 10 } }, { vp9: { quantizer: 300 } }, {}]);
await run("vp8-quantizer", { codec: "vp8", width: 32, height: 24, bitrateMode: "quantizer" }, many("I420", 32, 24, 1));
await run("screen", { codec: "vp8", width: 32, height: 24, contentHint: "text" }, many("I420", 32, 24, 3));
await run("screen9", { codec: "vp09.00.10.08", width: 32, height: 24, contentHint: "detail", scalabilityMode: "L1T2" }, many("I420", 32, 24, 4));
await run("rt", { codec: "vp8", width: 32, height: 24, latencyMode: "realtime", framerate: 60, bitrate: 50000 }, many("I420", 32, 24, 3));
await run("display", { codec: "vp8", width: 32, height: 24, displayWidth: 64, displayHeight: 24 }, many("I420", 32, 24, 1));
const colors: VideoFrame[] = [
  frame("I420", 32, 24, 0, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "smpte170m", transfer: "smpte170m", matrix: "smpte170m", fullRange: false } }),
  frame("I420", 32, 24, 1, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "smpte170m", transfer: "smpte170m", matrix: "smpte170m", fullRange: false } }),
  frame("I420", 32, 24, 2, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "bt2020", transfer: "pq", matrix: "bt2020-ncl", fullRange: true } }),
  frame("I420", 32, 24, 3, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, colorSpace: { primaries: "bt709" } }),
];
await run("colors9", { codec: "vp09.00.10.08", width: 32, height: 24 }, colors);
const turned: VideoFrame[] = [
  frame("I420", 32, 24, 0, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, rotation: 90 }),
  frame("I420", 32, 24, 1, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, rotation: 180 }),
];
await run("turned", { codec: "vp8", width: 32, height: 24 }, turned);
const cropped: VideoFrame[] = [
  frame("I420", 48, 32, 0, { format: "I420", codedWidth: 1, codedHeight: 1, timestamp: 0, visibleRect: { x: 8, y: 4, width: 32, height: 24 } }),
];
await run("cropped", { codec: "vp8", width: 32, height: 24 }, cropped);
await run("sw", { codec: "vp8", width: 32, height: 24, hardwareAcceleration: "prefer-software" }, many("I420", 32, 24, 1));
await run("manual", { codec: "vp8", width: 32, height: 24, scalabilityMode: "manual" }, many("I420", 32, 24, 1));
await run("vp8-long", { codec: "vp8", width: 64, height: 48 }, many("I420", 64, 48, 8), [{}, {}, {}, {}, {}, { keyFrame: true }]);
await run("vp9-cbr", { codec: "vp09.00.10.08", width: 96, height: 64, bitrate: 200000, bitrateMode: "constant", framerate: 25 }, many("I420", 96, 64, 6));
await run("vp8-l1t3", { codec: "vp8", width: 64, height: 48, scalabilityMode: "L1T3" }, many("I420", 64, 48, 6));
await run("vp9-l1t3", { codec: "vp09.00.10.08", width: 64, height: 48, scalabilityMode: "L1T3", bitrateMode: "constant", bitrate: 300000 }, many("I420", 64, 48, 6));
console.log("encode_vpx: ok");
