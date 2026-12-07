// `AudioEncoder`'s control queue as a page's program sees it: what the config
// is refused for at the call and what once it is worked, an input that does
// not match the config, a closed input, and what a reset and a close do to a
// flush still waiting.

function tryIt(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "ok");
  } catch (e) {
    const err = e as Error;
    console.log(label, err.name, err.message);
  }
}

function data(rate: number, channels: number, frames: number, timestamp: number): AudioData {
  const samples = new Float32Array(frames * channels);
  for (let i = 0; i < samples.length; i++) samples[i] = ((i * 37) % 200 - 100) / 400;
  return new AudioData({ format: "f32", sampleRate: rate, numberOfFrames: frames, numberOfChannels: channels, timestamp, data: samples });
}

async function support(config: AudioEncoderConfig): Promise<void> {
  try {
    const s = await AudioEncoder.isConfigSupported(config);
    const o = s.config.opus;
    console.log("supports", config.codec, config.numberOfChannels, config.sampleRate, s.supported, s.config.codec,
      s.config.bitrate ?? "-", o === undefined ? "no opus" : `${o.format} ${o.signal} ${o.application} ${o.frameDuration} ${o.complexity} ${o.packetlossperc} ${o.useinbandfec} ${o.usedtx}`);
  } catch (e) {
    const err = e as Error;
    console.log("supports throws", err.name, err.message);
  }
}

await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 2 });
await support({ codec: "opus", sampleRate: 44100, numberOfChannels: 1, bitrate: 64000, opus: { frameDuration: 40000 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 3 });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, bitrate: 5000 });
await support({ codec: "opus", sampleRate: 2000, numberOfChannels: 1 });
await support({ codec: "flac", sampleRate: 48000, numberOfChannels: 1 });
await support({ codec: "mp4a.40.2", sampleRate: 48000, numberOfChannels: 2 });
await support({ codec: "nope", sampleRate: 48000, numberOfChannels: 2 });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { complexity: 11 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { frameDuration: 3000 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { frameDuration: 150000 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { packetlossperc: 101 } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { format: "ogg" } });
await support({ codec: "opus", sampleRate: 48000, numberOfChannels: 0 });

const events: string[] = [];
const encoder = new AudioEncoder({
  output: (chunk: EncodedAudioChunk) => { events.push(`output ${chunk.timestamp} ${chunk.duration}`); },
  error: (e: DOMException) => { events.push(`error ${e.name}: ${e.message}`); },
});
let dequeues = 0;
encoder.ondequeue = () => { dequeues++; };
console.log("state", encoder.state, "queue", encoder.encodeQueueSize);
tryIt("encode unconfigured:", () => encoder.encode(data(48000, 1, 480, 0)));
await encoder.flush().then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
tryIt("configure no codec:", () => encoder.configure({ codec: "", sampleRate: 48000, numberOfChannels: 1 }));
tryIt("configure complexity:", () => encoder.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, opus: { complexity: 12 } }));
tryIt("configure low bitrate:", () => encoder.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 1, bitrate: 1000 }));
console.log("state", encoder.state);
encoder.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 1 });
const closed = data(48000, 1, 480, 0);
closed.close();
tryIt("encode closed input:", () => encoder.encode(closed));
const kept = data(48000, 1, 960, 0);
encoder.encode(kept);
console.log("input still open", kept.format, kept.numberOfFrames);
encoder.encode(data(48000, 1, 960, 20000));
console.log("queue", encoder.encodeQueueSize);
await encoder.flush();
console.log("flushed; queue", encoder.encodeQueueSize);
encoder.encode(data(48000, 1, 960, 0));
const aborted = encoder.flush();
encoder.reset();
console.log("after reset", encoder.state, encoder.encodeQueueSize);
await aborted.then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
encoder.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 2 });
encoder.encode(data(44100, 2, 441, 0));
await encoder.flush().then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
console.log("after a mismatch", encoder.state);
tryIt("reset closed:", () => encoder.reset());
tryIt("configure closed:", () => encoder.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 1 }));

async function refused(config: AudioEncoderConfig): Promise<void> {
  let seen = "";
  const e = new AudioEncoder({
    output: () => { seen += "output "; },
    error: (err: DOMException) => { seen += `${err.name}: ${err.message}`; },
  });
  e.configure(config);
  console.log(config.codec, config.numberOfChannels, "state after configure", e.state);
  await e.flush().catch((err: DOMException) => { seen += ` flush rejected ${err.name}: ${err.message}`; });
  console.log(config.codec, config.numberOfChannels, seen, "state", e.state);
}
await refused({ codec: "opus", sampleRate: 48000, numberOfChannels: 4 });
await refused({ codec: "vorbis", sampleRate: 48000, numberOfChannels: 2 });
await refused({ codec: "nothing", sampleRate: 48000, numberOfChannels: 2 });

const closing = new AudioEncoder({ output: () => {}, error: () => {} });
closing.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 1 });
closing.encode(data(48000, 1, 960, 0));
const last = closing.flush();
closing.close();
await last.then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
tryIt("close closed:", () => closing.close());
await new Promise((r) => setTimeout(r, 50));
for (const e of events) console.log(e);
console.log("dequeue events", dequeues > 0);
console.log("audio_encoder: ok");
