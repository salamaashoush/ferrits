// WebCodecs' AudioEncoder over Opus: packets as a page's encoder writes them,
// byte for byte, from 44.1 kHz resampled to 48, at 48 and 16 kHz with the
// complexity at 4 or below, in 10 and 30 ms packets, and in stereo. Every
// packet is timed from the first input by the frames before it, and the first
// carries the identification header.
//
// Above complexity 4 a packet in a few comes out a byte longer or shorter
// than the gate's Chromium, which links the system's libopus rather than the
// one Chrome ships; against Chrome for Testing every packet at every
// complexity is the same, but the gate asks the Chromium it finds, so the
// default complexity is held to its shape here and not its bytes.

function hex(b: Uint8Array): string {
  let s = "";
  for (const x of b) s += x.toString(16).padStart(2, "0");
  return s;
}

function sample(i: number, c: number): number {
  return ((i * (7919 + c * 13)) % 2000 - 1000) / 4000;
}

async function run(label: string, config: AudioEncoderConfig, frames: number, per: number, bytes: boolean): Promise<void> {
  const rate = config.sampleRate;
  const channels = config.numberOfChannels;
  let count = 0;
  const encoder = new AudioEncoder({
    output: (chunk: EncodedAudioChunk, metadata?: EncodedAudioChunkMetadata) => {
      count++;
      const data = new Uint8Array(chunk.byteLength);
      chunk.copyTo(data);
      const d = metadata?.decoderConfig;
      let described = "-";
      if (d !== undefined) {
        const desc = d.description;
        described = `${d.codec} ${d.sampleRate} ${d.numberOfChannels} ${desc === undefined ? "none" : hex(new Uint8Array(desc as ArrayBuffer))}`;
      }
      console.log(label, chunk.type, chunk.timestamp, chunk.duration, bytes ? `${chunk.byteLength} ${hex(data)}` : "", described);
    },
    error: (e: DOMException) => { console.log(label, "error", e.name, e.message); },
  });
  encoder.configure(config);
  for (let at = 0; at < frames; at += per) {
    const n = Math.min(per, frames - at);
    const data = new Float32Array(n * channels);
    for (let i = 0; i < n; i++) for (let c = 0; c < channels; c++) data[i * channels + c] = sample(at + i, c);
    encoder.encode(new AudioData({
      format: "f32", sampleRate: rate, numberOfFrames: n, numberOfChannels: channels,
      timestamp: 1000 + Math.round(at * 1e6 / rate), data,
    }));
  }
  console.log(label, "queued", encoder.encodeQueueSize);
  await encoder.flush();
  console.log(label, "packets", count, "queue", encoder.encodeQueueSize, encoder.state);
  encoder.close();
}

await run("mono 44.1k", { codec: "opus", sampleRate: 44100, numberOfChannels: 1, bitrate: 32000 }, 4410, 441, true);
await run("mono 48k", { codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { complexity: 4 } }, 4800, 480, true);
await run("mono 16k", { codec: "opus", sampleRate: 16000, numberOfChannels: 1, opus: { complexity: 3 } }, 1600, 160, true);
await run("mono 10ms", { codec: "opus", sampleRate: 16000, numberOfChannels: 1, opus: { frameDuration: 10000, complexity: 4 } }, 3200, 500, true);
await run("mono 30ms", { codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { frameDuration: 30000, complexity: 4 } }, 4800, 960, true);
await run("stereo", { codec: "opus", sampleRate: 48000, numberOfChannels: 2, opus: { complexity: 0 } }, 4800, 480, true);
await run("default", { codec: "opus", sampleRate: 48000, numberOfChannels: 2 }, 4800, 480, false);
console.log("encode_opus: ok");
