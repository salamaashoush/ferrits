// `AudioDecoder`'s control queue as a page's program sees it: the states,
// what each method throws and when, the queue size and its `dequeue` events,
// what a reset and a close do to a flush still waiting, and how a codec that
// will not open or a chunk that will not decode is reported.

function tryIt(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "ok");
  } catch (e) {
    const err = e as Error;
    console.log(label, err.name, err.message);
  }
}

// Mono 16-bit PCM, which every configuration below can decode.
function chunk(type: EncodedAudioChunkType, timestamp: number, frames: number): EncodedAudioChunk {
  const data = new Int16Array(frames);
  for (let i = 0; i < frames; i++) data[i] = (i * 97) % 2000 - 1000;
  return new EncodedAudioChunk({ type, timestamp, data });
}

const events: string[] = [];
let outputs = 0;
const decoder = new AudioDecoder({
  output: (d: AudioData) => {
    outputs++;
    events.push(`output ${d.format} ${d.numberOfFrames} ${d.timestamp} ${d.duration}`);
    d.close();
  },
  error: (e: DOMException) => { events.push(`error ${e.name}: ${e.message}`); },
});
let dequeues = 0;
decoder.ondequeue = () => { dequeues++; };
console.log("state", decoder.state, "queue", decoder.decodeQueueSize);
tryIt("decode unconfigured:", () => decoder.decode(chunk("key", 0, 8)));
await decoder.flush().then(() => console.log("flush unconfigured resolved"),
  (e: DOMException) => console.log("flush unconfigured rejected", e.name, e.message));
tryIt("configure no codec:", () => decoder.configure({ codec: " ", sampleRate: 8000, numberOfChannels: 1 }));
tryIt("configure no channels:", () => decoder.configure({ codec: "pcm-s16", sampleRate: 8000, numberOfChannels: 0 }));
tryIt("configure no rate:", () => decoder.configure({ codec: "pcm-s16", sampleRate: 0, numberOfChannels: 1 }));
tryIt("configure flac no description:", () => decoder.configure({ codec: "flac", sampleRate: 8000, numberOfChannels: 1 }));
tryIt("configure opus 6 no description:", () => decoder.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 6 }));
console.log("state after refusals", decoder.state);
decoder.configure({ codec: "pcm-s16", sampleRate: 8000, numberOfChannels: 1 });
console.log("state", decoder.state);
tryIt("delta first:", () => decoder.decode(chunk("delta", 0, 8)));
decoder.decode(chunk("key", 1000, 80));
console.log("queue after one", decoder.decodeQueueSize);
decoder.decode(chunk("delta", 11000, 40));
decoder.decode(chunk("delta", 99999, 8));
console.log("queue after three", decoder.decodeQueueSize);
await decoder.flush();
console.log("flushed; queue", decoder.decodeQueueSize, "outputs", outputs);
tryIt("delta after flush:", () => decoder.decode(chunk("delta", 0, 8)));
decoder.decode(chunk("key", 500000, 8));
const aborted = decoder.flush();
decoder.reset();
console.log("after reset", decoder.state, "queue", decoder.decodeQueueSize);
await aborted.then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
tryIt("decode after reset:", () => decoder.decode(chunk("key", 0, 8)));
decoder.configure({ codec: "ulaw", sampleRate: 8000, numberOfChannels: 2 });
decoder.decode(new EncodedAudioChunk({ type: "key", timestamp: 250, data: new Uint8Array([0, 255, 127, 128, 1, 254]) }));
const closing = decoder.flush();
decoder.close();
await closing.then(() => console.log("flush resolved"), (e: DOMException) => console.log("flush rejected", e.name, e.message));
console.log("after close", decoder.state, "queue", decoder.decodeQueueSize);
tryIt("configure closed:", () => decoder.configure({ codec: "pcm-s16", sampleRate: 8000, numberOfChannels: 1 }));
tryIt("decode closed:", () => decoder.decode(chunk("key", 0, 8)));
tryIt("reset closed:", () => decoder.reset());
tryIt("close closed:", () => decoder.close());
await decoder.flush().then(() => console.log("flush closed resolved"),
  (e: DOMException) => console.log("flush closed rejected", e.name, e.message));
await new Promise((r) => setTimeout(r, 50));
for (const e of events) console.log(e);
console.log("dequeue events", dequeues > 0);

// A codec nobody decodes, and one that will not open with its description.
async function refused(config: AudioDecoderConfig): Promise<void> {
  const support = await AudioDecoder.isConfigSupported(config);
  console.log(config.codec, "supported", support.supported, "echoes", support.config.codec, support.config.sampleRate,
    support.config.numberOfChannels, support.config.description === undefined ? "no description" : "a description");
  let seen = "";
  const d = new AudioDecoder({
    output: () => { seen += "output "; },
    error: (e: DOMException) => { seen += `${e.name}: ${e.message}`; },
  });
  d.configure(config);
  console.log(config.codec, "state after configure", d.state);
  const f = d.flush();
  await f.then(() => { seen += " flush resolved"; }, (e: DOMException) => { seen += ` flush rejected ${e.name}: ${e.message}`; });
  console.log(config.codec, seen, "state", d.state);
}
await refused({ codec: "no-such-codec", sampleRate: 48000, numberOfChannels: 2 });
await refused({ codec: "mp4a.40.1", sampleRate: 48000, numberOfChannels: 2 });
await refused({ codec: "opus", sampleRate: 48000, numberOfChannels: 2, description: new Uint8Array(10) });

// A chunk the codec refuses.
{
  let seen = "";
  const d = new AudioDecoder({
    output: () => { seen += "output "; },
    error: (e: DOMException) => { seen += `${e.name}: ${e.message}`; },
  });
  d.configure({ codec: "opus", sampleRate: 48000, numberOfChannels: 2 });
  d.decode(new EncodedAudioChunk({ type: "key", timestamp: 0, data: new Uint8Array([0xff, 0xff, 0xff]) }));
  await d.flush().catch((e: DOMException) => { seen += ` flush rejected ${e.name}: ${e.message}`; });
  console.log("bad opus:", seen, "state", d.state);
}
console.log("audio_decoder: ok");
