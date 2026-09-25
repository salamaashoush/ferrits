// `AudioData`: what it holds, how `copyTo` converts between the eight sample
// formats, and what it refuses. The conversions are Chrome's: through a
// float bus, with the integer formats scaled differently either side of
// zero and clipped.

function floats(label: string, values: Float32Array): void {
  const out: string[] = [];
  for (let i = 0; i < values.length; i++) out.push(String(values[i]));
  console.log(label, out.join(" "));
}

// A plane copied out in `format`, each sample read back as the number it is.
function plane(label: string, data: AudioData, index: number, format: AudioSampleFormat): void {
  const size = data.allocationSize({ planeIndex: index, format });
  const bytes = new ArrayBuffer(size);
  data.copyTo(bytes, { planeIndex: index, format });
  const view = new DataView(bytes);
  const width = format.startsWith("u8") ? 1 : format.startsWith("s16") ? 2 : 4;
  const out: string[] = [];
  for (let i = 0; i < size / width; i++) {
    const v = width === 1 ? view.getUint8(i)
      : width === 2 ? view.getInt16(i * 2, true)
      : format.startsWith("s32") ? view.getInt32(i * 4, true)
      : view.getFloat32(i * 4, true);
    out.push(String(v));
  }
  console.log(label, `(${size} bytes):`, out.join(" "));
}

function fail(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "did not throw");
  } catch (e) {
    const err = e as Error;
    console.log(label, err.name, err.message);
  }
}

const samples = new Float32Array([0, 0.5, -0.5, 1, -1, 1.5, -1.5, 0.25, -0.25, 0.999, -0.999, 0.0001]);
const planar = new AudioData({
  format: "f32-planar",
  sampleRate: 48000,
  numberOfFrames: 6,
  numberOfChannels: 2,
  timestamp: 1000,
  data: samples,
});
console.log("format", planar.format, "rate", planar.sampleRate, "frames", planar.numberOfFrames,
  "channels", planar.numberOfChannels, "duration", planar.duration, "timestamp", planar.timestamp);

const FORMATS: AudioSampleFormat[] = ["u8", "s16", "s32", "f32", "u8-planar", "s16-planar", "s32-planar", "f32-planar"];
for (const format of FORMATS) {
  const planes = format.endsWith("-planar") ? 2 : 1;
  for (let p = 0; p < planes; p++) plane(`${format} plane ${p}`, planar, p, format);
}

// A window of frames out of the middle.
const part = new Float32Array(2);
planar.copyTo(part, { planeIndex: 1, frameOffset: 3, frameCount: 2 });
floats("plane 1 frames 3..5:", part);

// Integer data in, float out, and back.
const ints = new Int16Array([0, 1, -1, 32767, -32768, 16384, -16384, 12345]);
const s16 = new AudioData({
  format: "s16",
  sampleRate: 22050,
  numberOfFrames: 4,
  numberOfChannels: 2,
  timestamp: -5,
  data: ints,
});
console.log("s16 duration", s16.duration, "timestamp", s16.timestamp);
const FROM_S16: AudioSampleFormat[] = ["f32-planar", "u8", "s32-planar", "s16-planar"];
for (const format of FROM_S16) {
  const planes = format.endsWith("-planar") ? 2 : 1;
  for (let p = 0; p < planes; p++) plane(`s16 as ${format} plane ${p}`, s16, p, format);
}

const u8 = new AudioData({
  format: "u8-planar", sampleRate: 8000, numberOfFrames: 3, numberOfChannels: 1, timestamp: 0,
  data: new Uint8Array([0, 128, 255]),
});
const u8f = new Float32Array(3);
u8.copyTo(u8f, { planeIndex: 0, format: "f32" });
floats("u8 as f32:", u8f);

const s32 = new AudioData({
  format: "s32", sampleRate: 44100, numberOfFrames: 4, numberOfChannels: 1, timestamp: 0,
  data: new Int32Array([2147483647, -2147483648, 123456789, -7]),
});
const s32f = new Float32Array(4);
s32.copyTo(s32f, { planeIndex: 0, format: "f32-planar" });
floats("s32 as f32:", s32f);
plane("s32 as s16", s32, 0, "s16");

// What the casts make of the values no integer holds.
const odd = new AudioData({
  format: "f32-planar", sampleRate: 48000, numberOfFrames: 3, numberOfChannels: 1, timestamp: 0,
  data: new Float32Array([NaN, Infinity, -Infinity]),
});
for (const format of ["u8", "s16", "s32", "f32"] as const) plane(`NaN and infinities as ${format}`, odd, 0, format);

// Durations the microsecond rounding decides.
for (const [frames, rate] of [[1, 44100], [441, 44100], [1024, 44100], [960, 48000], [7, 3000], [1, 768000]]) {
  const d = new AudioData({
    format: "f32", sampleRate: rate!, numberOfFrames: frames!, numberOfChannels: 1, timestamp: 0,
    data: new Float32Array(frames!),
  });
  console.log("duration of", frames, "at", rate, "is", d.duration);
}

const copy = planar.clone();
planar.close();
console.log("closed:", planar.format, planar.sampleRate, planar.numberOfFrames, planar.numberOfChannels, planar.duration, planar.timestamp);
console.log("clone keeps:", copy.format, copy.numberOfFrames, copy.timestamp);
fail("copyTo closed:", () => planar.copyTo(new ArrayBuffer(64), { planeIndex: 0 }));
fail("allocationSize closed:", () => planar.allocationSize({ planeIndex: 0 }));
fail("clone closed:", () => planar.clone());
fail("plane past the channels:", () => copy.allocationSize({ planeIndex: 2 }));
fail("interleaved plane 1:", () => copy.allocationSize({ planeIndex: 1, format: "f32" }));
fail("offset past the end:", () => copy.allocationSize({ planeIndex: 0, frameOffset: 6 }));
fail("count past the end:", () => copy.allocationSize({ planeIndex: 0, frameOffset: 2, frameCount: 5 }));
fail("destination too small:", () => copy.copyTo(new ArrayBuffer(4), { planeIndex: 0 }));
fail("no channels:", () => new AudioData({ format: "f32", sampleRate: 48000, numberOfFrames: 1, numberOfChannels: 0, timestamp: 0, data: new Float32Array(1) }));
fail("no frames:", () => new AudioData({ format: "f32", sampleRate: 48000, numberOfFrames: 0, numberOfChannels: 1, timestamp: 0, data: new Float32Array(1) }));
fail("too little data:", () => new AudioData({ format: "s16", sampleRate: 48000, numberOfFrames: 4, numberOfChannels: 2, timestamp: 0, data: new Uint8Array(15) }));
fail("rate too low:", () => new AudioData({ format: "f32", sampleRate: 2999, numberOfFrames: 1, numberOfChannels: 1, timestamp: 0, data: new Float32Array(1) }));
fail("rate too high:", () => new AudioData({ format: "f32", sampleRate: 768001, numberOfFrames: 1, numberOfChannels: 1, timestamp: 0, data: new Float32Array(1) }));
fail("too many channels:", () => new AudioData({ format: "u8", sampleRate: 48000, numberOfFrames: 1, numberOfChannels: 33, timestamp: 0, data: new Uint8Array(33) }));

// The data is copied, so writing the source afterwards changes nothing.
const source = new Float32Array([0.25, 0.5]);
const held = new AudioData({ format: "f32", sampleRate: 48000, numberOfFrames: 2, numberOfChannels: 1, timestamp: 0, data: source });
source[0] = 0.75;
const back = new Float32Array(2);
held.copyTo(back, { planeIndex: 0 });
floats("after writing the source:", back);

// `transfer` detaches the buffer it names.
const moved = new Float32Array([0.125, 0.25]);
new AudioData({ format: "f32", sampleRate: 48000, numberOfFrames: 2, numberOfChannels: 1, timestamp: 0, data: moved, transfer: [moved.buffer] });
console.log("transferred buffer detached:", moved.buffer.detached, moved.length);
console.log("audio_data: ok");
