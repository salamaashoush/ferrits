// `VideoEncoder`'s control queue as a page's program sees it: what a config is
// refused for at the call and what once it is worked, a closed frame and a
// turned one, an I422 frame converted on the way in, what a reset and a close
// do to a flush still waiting, and a second configure that the encoder takes
// as a change of options.

// A call that returns says so in a word other than "ok", which is what the
// page harness takes for the end of the program.
function tryIt(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "returned");
  } catch (e) {
    const err = e as Error;
    console.log(label, err.name, err.message);
  }
}

function digest(bytes: Uint8Array): string {
  let h = 2166136261;
  for (let i = 0; i < bytes.length; i++) h = Math.imul(h ^ bytes[i]!, 16777619) >>> 0;
  return h.toString(16).padStart(8, "0");
}

function frame(w: number, h: number, t: number, rotation = 0, format: VideoPixelFormat = "I420"): VideoFrame {
  const size = format === "I422" ? w * h * 2 : w * h + 2 * Math.ceil(w / 2) * Math.ceil(h / 2);
  const data = new Uint8Array(size);
  for (let i = 0; i < size; i++) data[i] = (i * 13 + (i >> 4) + t * 7) & 255;
  return new VideoFrame(data, { format, codedWidth: w, codedHeight: h, timestamp: t * 1000, rotation });
}

async function support(config: VideoEncoderConfig): Promise<void> {
  try {
    const s = await VideoEncoder.isConfigSupported(config);
    console.log("supports", config.codec, s.supported, JSON.stringify(s.config));
  } catch (e) {
    const err = e as Error;
    console.log("supports throws", err.name, err.message);
  }
}

await support({ codec: "vp8", width: 640, height: 480 });
await support({ codec: "vp09.00.10.08", width: 64, height: 48, bitrate: 500000, bitrateMode: "constant", framerate: 25,
  scalabilityMode: "L1T3", latencyMode: "realtime", contentHint: "motion", displayWidth: 128, displayHeight: 48 });
await support({ codec: "vp09.01.10.08.03", width: 64, height: 48 });
await support({ codec: "vp09.01.10.08", width: 64, height: 48 });
await support({ codec: "vp09.02.10.10", width: 64, height: 48, avc: { format: "annexb" } });
await support({ codec: "vp8", width: 64, height: 48, bitrateMode: "quantizer" });
await support({ codec: "vp09.00.10.08", width: 64, height: 48, bitrateMode: "quantizer" });
await support({ codec: "vp8", width: 64, height: 48, hardwareAcceleration: "prefer-hardware" });
await support({ codec: "vp8", width: 64, height: 48, alpha: "keep" });
await support({ codec: "vp8", width: 64, height: 48, framerate: 0.00001 });
await support({ codec: "vp8", width: 64, height: 48, scalabilityMode: "L3T3" });
await support({ codec: "vp8", width: 40000, height: 48 });
await support({ codec: "hvc1.1.6.L93.B0", width: 64, height: 48 });
await support({ codec: "nope", width: 64, height: 48 });
await support({ codec: "", width: 64, height: 48 });
await support({ codec: "vp8", width: 0, height: 48 });
await support({ codec: "vp8", width: -1, height: 48 });
await support({ codec: "vp8", width: 64, height: 48, bitrate: 0 });
await support({ codec: "vp8", width: 64, height: 48, displayHeight: 48 });
await support({ codec: "vp8", width: 64, height: 48, displayWidth: 0, displayHeight: 48 });
await support({ codec: "vp8", width: 64, height: 48, framerate: NaN });

const events: string[] = [];
const encoder = new VideoEncoder({
  output: (chunk: EncodedVideoChunk, meta?: EncodedVideoChunkMetadata) => {
    const bytes = new Uint8Array(chunk.byteLength);
    chunk.copyTo(bytes);
    events.push(`output ${chunk.type} ${chunk.timestamp} ${chunk.duration} ${digest(bytes)} ${JSON.stringify(meta)}`);
  },
  error: (e: DOMException) => { events.push(`error ${e.name}: ${e.message}`); },
});
let dequeues = 0;
encoder.ondequeue = () => { dequeues++; };
console.log("state", encoder.state, "queue", encoder.encodeQueueSize);
const early = frame(32, 24, 0);
tryIt("encode unconfigured:", () => encoder.encode(early));
await encoder.flush().then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
tryIt("configure no codec:", () => encoder.configure({ codec: " ", width: 32, height: 24 }));
tryIt("configure width:", () => encoder.configure({ codec: "vp8", width: 4294967296, height: 24 }));
console.log("state", encoder.state);
encoder.configure({ codec: "vp8", width: 32, height: 24 });
const closed = frame(32, 24, 0);
closed.close();
tryIt("encode closed frame:", () => encoder.encode(closed));
encoder.encode(early);
console.log("frame still open", early.format, early.codedWidth, "queue", encoder.encodeQueueSize);
const turned = frame(32, 24, 1, 90);
tryIt("encode turned frame:", () => encoder.encode(turned));
turned.close();
encoder.encode(frame(32, 24, 1), { keyFrame: true });
await encoder.flush();
console.log("flushed; queue", encoder.encodeQueueSize);
encoder.configure({ codec: "vp8", width: 16, height: 16, bitrate: 100000 });
encoder.encode(early);
await encoder.flush();
encoder.configure({ codec: "vp8", width: 16, height: 16, bitrate: 100000, displayWidth: 32, displayHeight: 16 });
encoder.encode(early);
await encoder.flush();
encoder.encode(frame(32, 24, 2));
const aborted = encoder.flush();
encoder.reset();
console.log("after reset", encoder.state, encoder.encodeQueueSize);
await aborted.then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
encoder.configure({ codec: "vp09.00.10.08", width: 32, height: 24 });
encoder.encode(early);
await encoder.flush();
encoder.configure({ codec: "vp09.00.10.08", width: 48, height: 32 });
encoder.encode(early);
await encoder.flush();
encoder.encode(frame(32, 24, 3, 0, "I422"));
await encoder.flush().then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
console.log("after an I422 frame", encoder.state);
encoder.close();
tryIt("reset closed:", () => encoder.reset());
tryIt("configure closed:", () => encoder.configure({ codec: "vp8", width: 32, height: 24 }));
tryIt("encode closed:", () => encoder.encode(early));
early.close();

async function refused(config: VideoEncoderConfig): Promise<void> {
  let seen = "";
  const e = new VideoEncoder({
    output: () => { seen += "output "; },
    error: (err: DOMException) => { seen += `${err.name}: ${err.message}`; },
  });
  e.configure(config);
  console.log(config.codec, "state after configure", e.state, seen === "" ? "no error yet" : seen);
  if (e.state !== "closed") {
    await e.flush().catch((err: DOMException) => { seen += ` flush rejected ${err.name}: ${err.message}`; });
  }
  console.log(config.codec, seen, "state", e.state);
}
await refused({ codec: "vp8", width: 32, height: 24, alpha: "keep" });
await refused({ codec: "vp8", width: 32, height: 24, framerate: 2000000000 });
await refused({ codec: "vp8", width: 32, height: 24, scalabilityMode: "S2T1" });
await refused({ codec: "nothing", width: 32, height: 24 });
await refused({ codec: "vp8", width: 32, height: 40000 });
await refused({ codec: "vp8", width: 30000, height: 30000 });
await refused({ codec: "vp8", width: 32, height: 24, hardwareAcceleration: "prefer-hardware" });
await refused({ codec: "hvc1.1.6.L93.B0", width: 32, height: 24 });
await refused({ codec: "hvc1.2.4.L93.B0", width: 32, height: 24 });
await refused({ codec: "hvc1.3.E.L93.B0", width: 32, height: 24 });
await refused({ codec: "vp09.01.10.08", width: 32, height: 24 });
await refused({ codec: "vp09.00.10.10", width: 32, height: 24 });
await refused({ codec: "vp8", width: 32, height: 24, bitrateMode: "quantizer" });

const closing = new VideoEncoder({ output: () => {}, error: () => {} });
closing.configure({ codec: "vp8", width: 32, height: 24 });
const last = frame(32, 24, 0);
closing.encode(last);
last.close();
const pending = closing.flush();
closing.close();
await pending.then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
tryIt("close closed:", () => closing.close());
await new Promise((r) => setTimeout(r, 50));
for (const e of events) console.log(e);
console.log("dequeue events", dequeues > 0);
console.log("video_encoder: ok");
