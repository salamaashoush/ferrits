// Web IDL's reading of the WebCodecs dictionaries as Chrome's bindings word
// it: an [EnforceRange] integer that is NaN, infinite or out of range, each
// refused in words of its own; an enum member of a dictionary inside
// another, refused under both; and what isConfigSupported copies back, in
// code point order with Chrome's defaults.

function tryIt(label: string, f: () => void): void {
  try { f(); console.log(label, "returned"); } catch (e) { const err = e as Error; console.log(label, err.name, err.message); }
}
async function tryAsync(label: string, p: () => Promise<unknown>): Promise<void> {
  try { await p(); console.log(label, "resolved"); } catch (e) { const err = e as Error; console.log(label, err.name, err.message); }
}
async function support(config: AudioEncoderConfig): Promise<void> {
  try {
    const s = await AudioEncoder.isConfigSupported(config);
    console.log("supports", s.supported, JSON.stringify(s.config));
  } catch (e) {
    const err = e as Error;
    console.log("throws", err.name, err.message);
  }
}
const px = new Uint8Array(64 * 4);
for (const v of [NaN, Infinity, -Infinity, -1, 4294967296, 1.5]) {
  tryIt(`frame codedWidth ${v}`, () => new VideoFrame(px, { format: "RGBA", codedWidth: v, codedHeight: 4, timestamp: 0 }).close());
  tryIt(`frame displayWidth ${v}`, () => new VideoFrame(px, { format: "RGBA", codedWidth: 4, codedHeight: 4, timestamp: 0, displayWidth: v, displayHeight: 4 }).close());
  tryIt(`frame timestamp ${v}`, () => new VideoFrame(px, { format: "RGBA", codedWidth: 4, codedHeight: 4, timestamp: v }).close());
  tryIt(`frame duration ${v}`, () => new VideoFrame(px, { format: "RGBA", codedWidth: 4, codedHeight: 4, timestamp: 0, duration: v }).close());
  tryIt(`frame layout offset ${v}`, () => new VideoFrame(px, { format: "RGBA", codedWidth: 4, codedHeight: 4, timestamp: 0, layout: [{ offset: v, stride: 16 }] }).close());
  tryIt(`audio frames ${v}`, () => new AudioData({ format: "f32", sampleRate: 48000, numberOfFrames: v, numberOfChannels: 1, timestamp: 0, data: new Float32Array(4) }).close());
  tryIt(`audio channels ${v}`, () => new AudioData({ format: "f32", sampleRate: 48000, numberOfFrames: 4, numberOfChannels: v, timestamp: 0, data: new Float32Array(4) }).close());
  tryIt(`audio timestamp ${v}`, () => new AudioData({ format: "f32", sampleRate: 48000, numberOfFrames: 4, numberOfChannels: 1, timestamp: v, data: new Float32Array(4) }).close());
  await tryAsync(`decoder codedWidth ${v}`, () => VideoDecoder.isConfigSupported({ codec: "vp8", codedWidth: v, codedHeight: 4 }));
  await tryAsync(`encoder height ${v}`, () => VideoEncoder.isConfigSupported({ codec: "vp8", width: 4, height: v }));
  await tryAsync(`encoder displayWidth ${v}`, () => VideoEncoder.isConfigSupported({ codec: "vp8", width: 4, height: 4, displayWidth: v, displayHeight: 4 }));
}

const bad = "nope" as unknown as AvcBitstreamFormat;
await tryAsync("avc format", () => VideoEncoder.isConfigSupported({ codec: "vp8", width: 4, height: 4, avc: { format: bad } }));
await tryAsync("hevc format", () => VideoEncoder.isConfigSupported({ codec: "vp8", width: 4, height: 4, hevc: { format: "nope" as unknown as HevcBitstreamFormat } }));
await tryAsync("decoder colorSpace", () => VideoDecoder.isConfigSupported({ codec: "vp8", colorSpace: { matrix: "nope" as unknown as VideoMatrixCoefficients } }));
await tryAsync("opus signal", () => AudioEncoder.isConfigSupported({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { signal: "nope" as unknown as OpusSignal } }));
await tryAsync("aac format", () => AudioEncoder.isConfigSupported({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, aac: { format: "nope" as unknown as AacBitstreamFormat } }));
await tryAsync("bitrate mode", () => AudioEncoder.isConfigSupported({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, bitrateMode: "nope" as unknown as BitrateMode }));
await tryAsync("decoder audio rate", () => AudioDecoder.isConfigSupported({ codec: "opus", sampleRate: NaN, numberOfChannels: 1 }));
await tryAsync("decoder audio channels", () => AudioDecoder.isConfigSupported({ codec: "opus", sampleRate: 48000, numberOfChannels: -1 }));

await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2 });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, bitrate: 64000, bitrateMode: "constant", opus: { complexity: 5 }, aac: { format: "adts" }, flac: { blockSize: 4096 } });
await support({ codec: "flac", sampleRate: 48000, numberOfChannels: 2, flac: {} });
await support({ codec: "opus", sampleRate: -1, numberOfChannels: 2 });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 4294967296 });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, bitrate: NaN });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, opus: { complexity: -1 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, opus: { frameDuration: 1e20 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, opus: { packetlossperc: 5e9 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, flac: { compressLevel: -3 } });
await support({ codec: "opus", sampleRate: 1.5, numberOfChannels: 2.9 });
const e = new AudioEncoder({ output: () => {}, error: () => {} });
e.close();
try { e.configure({ codec: "opus", sampleRate: -1, numberOfChannels: 2 }); } catch (x) { const err = x as Error; console.log("closed configure", err.name, err.message); }

async function decoderCopy(config: AudioDecoderConfig): Promise<void> {
  const s = await AudioDecoder.isConfigSupported(config);
  console.log("audio decoder copy", s.supported, JSON.stringify(s.config));
}
await decoderCopy({ codec: "opus", sampleRate: 48000.7, numberOfChannels: 2.2 });
await decoderCopy({ codec: "vorbis", sampleRate: 44100, numberOfChannels: 1, description: new Uint8Array([1, 2, 3]) });
console.log("webidl_dictionaries: ok");
