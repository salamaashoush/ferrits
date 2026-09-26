// AV1 through dav1d as a page decodes it: libaom encodes of a test pattern
// at eight and ten bits, in 4:4:4 and monochrome, and with a colour space in
// the sequence header, which a frame takes over the configuration's. Every
// decoded frame is compared byte for byte.

function b64(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

// FNV-1a over the bytes, kept to 32 bits at every step.
function digest(bytes: Uint8Array): string {
  let h = 2166136261;
  for (let i = 0; i < bytes.length; i++) h = Math.imul(h ^ bytes[i]!, 16777619) >>> 0;
  return h.toString(16).padStart(8, "0");
}

// IVF: a header whose length is at byte 6, then twelve bytes before each
// frame, the first four its size.
function frames(ivf: Uint8Array): Uint8Array[] {
  const view = new DataView(ivf.buffer, ivf.byteOffset, ivf.byteLength);
  const out: Uint8Array[] = [];
  let at = view.getUint16(6, true);
  while (at + 12 <= ivf.length) {
    const size = view.getUint32(at, true);
    out.push(ivf.subarray(at + 12, at + 12 + size));
    at += 12 + size;
  }
  return out;
}

function rect(r: DOMRectReadOnly | null): string {
  return r === null ? "null" : `${r.x},${r.y},${r.width}x${r.height}`;
}

// What a page can see of a frame: its description, its planes as `copyTo`
// lays them out, and the same converted to RGBA.
async function describe(label: string, f: VideoFrame): Promise<void> {
  const own = new Uint8Array(f.allocationSize());
  await f.copyTo(own);
  const rgbaOptions: VideoFrameCopyToOptions = { format: "RGBA" };
  const rgba = new Uint8Array(f.allocationSize(rgbaOptions));
  await f.copyTo(rgba, rgbaOptions);
  console.log(label, f.format, f.codedWidth, f.codedHeight, rect(f.visibleRect), f.displayWidth, f.displayHeight,
    f.timestamp, f.duration, JSON.stringify(f.colorSpace.toJSON()), digest(own), digest(rgba));
}

interface Stream {
  label: string;
  codec: string;
  ivf: string;
  // Every how many frames the encoder put a key frame.
  gop: number;
  config?: VideoDecoderConfig;
}

// The stream decoded twice around a flush, which opens the codec afresh,
// every output described once the second flush settles.
async function run(s: Stream): Promise<void> {
  const chunks = frames(b64(s.ivf));
  const got: VideoFrame[] = [];
  let failure = "";
  const decoder = new VideoDecoder({ output: (f) => got.push(f), error: (e) => { failure = `${e.name} ${e.message}`; } });
  const config: VideoDecoderConfig = s.config ?? { codec: s.codec };
  console.log(s.label, "supported", (await VideoDecoder.isConfigSupported(config)).supported);
  decoder.configure(config);
  const half = Math.min(chunks.length, s.gop);
  for (let i = 0; i < half; i++) {
    decoder.decode(new EncodedVideoChunk({ type: i % s.gop === 0 ? "key" : "delta", timestamp: i * 33333, duration: 33333, data: chunks[i]! }));
  }
  await decoder.flush();
  console.log(s.label, "after the first flush", got.length);
  for (let i = half; i < chunks.length; i++) {
    decoder.decode(new EncodedVideoChunk({ type: i % s.gop === 0 ? "key" : "delta", timestamp: i * 33333, data: chunks[i]! }));
  }
  await decoder.flush().catch((e: DOMException) => console.log(s.label, "flush", e.name, e.message));
  console.log(s.label, "outputs", got.length, failure);
  for (let i = 0; i < got.length; i++) {
    await describe(`${s.label} ${i}`, got[i]!);
    got[i]!.close();
  }
  decoder.close();
}

const STREAMS: Stream[] = [
  {
    label: "av1",
    codec: "av01.0.04M.08",
    gop: 4,
    ivf:
      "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",
  },
  {
    label: "av1 low delay",
    codec: "av01.0.04M.08",
    gop: 4,
    config: { codec: "av01.0.04M.08", optimizeForLatency: true, codedWidth: 64, codedHeight: 48 },
    ivf:
      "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",
  },
  {
    label: "av1 10-bit",
    codec: "av01.0.04M.10",
    gop: 4,
    ivf:
      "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" +
      "AAAAABIAMhEyAwAGgACjQ8AAAQAAEACa4A==",
  },
  {
    label: "av1 444",
    codec: "av01.1.04M.08",
    gop: 3,
    ivf:
      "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",
  },
  {
    label: "av1 mono",
    codec: "av01.0.04M.08.1.110.01.01.01.0",
    gop: 3,
    ivf:
      "REtJRgAAIABBVjAxMAAgAAoAAAABAAAABgAAAAAAAAC5AAAAAAAAAAAAAAASAAoKAAAAAqX/Nr5KgDKoARQAIADwkJYyLhokODsffCSn" +
      "jw1CPXNfkg9ps2D4omA16cMurb95VoQ0mIprwrf/0IQhRFua5uo4Hlfdw5X0Q5RJGKZC3fGU1rhxhLvJr/6STM+eJrEVrS6m7iRyN/94" +
      "nJFdNHj8PppxEKuG23rr5Wj4UwhFouWn4R20v19ohvHmVKbR6LT3WxMNEML27F8Sv01RVBY00JKtf7OKOwH/oDiYQfxiKMAK9BUAAAAB" +
      "AAAAAAAAABIAMhEzAeBAAAAGgQAACAAgAN0QwkkAAAACAAAAAAAAABIAMkUyAuCCAAAjQQAABAFQAO4F9qTjcJJ3m9GCDbc0+3wJSwco" +
      "dmQJJFF+IbbtA7vk1N4vuyH4F8++Fzo3lnMOFnh0NlZGjuC4AAAAAwAAAAAAAAASAAoKAAAAAqX/Nr5KgDKnARQAIADrjoXlDMbs6+DL" +
      "mzTjtjfo8+GkpK9N4MKYZ58Fx0S7twOPms3WZWqMdBSQRdxEc++Mz7YK/92+GRec1ZTB0Z9ADrnHQASJz51lfGq/ck3mEsBpadEj+CUw" +
      "+8ThvNPUQs9nJ1I4ELxxUxY5ffBZzcpjzRPeUAdlHZJf5ySwzQWJkJdyXXWtL7QlRtjwJ+QNhcGJae97L8hqtXT3ESjyUCZa07euRQAA" +
      "AAQAAAAAAAAAEgAyQTIB4EAAACNAgAAEABAA6jmfofx7nX88Q1kcbLNd7dWvUV6nuhCfhdey1zTyX+3JSAAAAAjFY7H3XCsrhWVsgz74" +
      "FAAAAAUAAAAAAAAAEgAyEDMC4IIAAAaBgAAIACAAreA=",
  },
  {
    label: "av1 colour",
    codec: "av01.0.04M.08",
    gop: 3,
    ivf:
      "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" +
      "bum9VgdhAjil+gqpZR4fJeVCW6YZGmkKSPfFIw==",
  },
  {
    label: "av1 colour config",
    codec: "av01.0.04M.08",
    gop: 3,
    config: { codec: "av01.0.04M.08", colorSpace: { primaries: "bt2020", transfer: "bt709", matrix: "bt2020-ncl", fullRange: false } },
    ivf:
      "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" +
      "bum9VgdhAjil+gqpZR4fJeVCW6YZGmkKSPfFIw==",
  },
  {
    label: "av1 aspect",
    codec: "av01.0.04M.08",
    gop: 4,
    config: { codec: "av01.0.04M.08", displayAspectWidth: 16, displayAspectHeight: 9, rotation: 270, flip: true },
    ivf:
      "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",
  },
];

for (const s of STREAMS) await run(s);
console.log("decode_av1: ok");
