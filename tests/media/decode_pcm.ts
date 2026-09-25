// WebCodecs over the PCM codecs: what format each decodes into, 24-bit
// widened into the top of 32, G.711 expanded to 16, and the samples exact.
// Chrome labels 24-bit PCM `s32` and its renderer dies copying one out, so
// that codec's outputs are described and not read.

function samples(data: AudioData, format: AudioSampleFormat): string {
  const size = data.allocationSize({ planeIndex: 0, format });
  const bytes = new ArrayBuffer(size);
  data.copyTo(bytes, { planeIndex: 0, format });
  const view = new DataView(bytes);
  const width = format.startsWith("u8") ? 1 : format.startsWith("s16") ? 2 : 4;
  const out: string[] = [];
  for (let i = 0; i < size / width; i++) {
    out.push(String(width === 1 ? view.getUint8(i)
      : width === 2 ? view.getInt16(i * 2, true)
      : format.startsWith("s32") ? view.getInt32(i * 4, true)
      : view.getFloat32(i * 4, true)));
  }
  return out.join(" ");
}

async function decode(codec: string, channels: number, chunks: Uint8Array[], read: boolean = true): Promise<void> {
  const outputs: AudioData[] = [];
  const decoder = new AudioDecoder({
    output: (d: AudioData) => { outputs.push(d); },
    error: (e: DOMException) => { console.log(codec, "error", e.name, e.message); },
  });
  decoder.configure({ codec, sampleRate: 8000, numberOfChannels: channels });
  let timestamp = 125;
  for (const data of chunks) {
    decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, data }));
    timestamp += 1000000;
  }
  await decoder.flush();
  for (const d of outputs) {
    console.log(codec, d.format, d.numberOfFrames, d.numberOfChannels, d.timestamp, d.duration);
    if (read) {
      console.log("  own:", samples(d, d.format!));
      console.log("  f32:", samples(d, "f32"));
    }
    d.close();
  }
  decoder.close();
}

const ramp = (n: number, f: (i: number) => number): Uint8Array => {
  const out = new Uint8Array(n);
  for (let i = 0; i < n; i++) out[i] = f(i) & 0xff;
  return out;
};

await decode("pcm-u8", 1, [ramp(6, (i) => i * 51), ramp(3, (i) => 128 + i)]);
await decode("pcm-s16", 2, [ramp(8, (i) => i * 37 + 200), ramp(7, (i) => 255 - i * 3)]);
await decode("pcm-s24", 1, [ramp(9, (i) => i * 29 + 7), ramp(6, (i) => i)], false);
await decode("pcm-s32", 1, [ramp(12, (i) => i * 53 + 128)]);
const floats = new Float32Array([0, 0.5, -0.25, 1.5, -2, 0.125]);
await decode("pcm-f32", 2, [new Uint8Array(floats.buffer)]);
await decode("ulaw", 1, [ramp(8, (i) => i * 33)]);
await decode("alaw", 2, [ramp(8, (i) => 255 - i * 33)]);
await decode("PCM-S16", 1, [ramp(4, (i) => i)]);
console.log("decode_pcm: ok");
