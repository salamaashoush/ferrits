// WebCodecs over HE-AAC from the ISO/IEC 14496-26 conformance set, whose rate
// the decoder learns is twice the config's core rate. FFmpeg's C build and
// its x86 build differ by 1.4e-5 on spectral band replication, and a page
// runs the second.
// tolerance: 5e-5

interface Stream {
  label: string;
  codec: string;
  rate: number;
  channels: number;
  description: string | null;
  packets: [number, number, string][];
}

const STREAMS: Stream[] = [
  {
    label: "he",
    codec: "mp4a.40.5",
    rate: 44100,
    channels: 2,
    description: "E4g=",
    packets: [
      [0, 46440, "AUAgBr1eAAagAAAAAAAADe2AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABw="],
      [46440, 46440, "AUAgBp0GoAIAAAACAA3toAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAHA=="],
      [92880, 46440, "AUBABp0GoAQAAAAEAA3twAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAABw="],
      [139320, 46440, "AT6e2bkeHRcDno4CLnocTXto0B/rss0Ws8bposdL9ADTQ0IpAPL1RERETk0tmcggtL6dOdPhaxWtR/T+mY1fdP6X9UajXamEmC0LdfdSdKTpkRguRD53UvnpaVaWslVSyUii0lVKJSlWlKWJKqLJAWsK1D+l/U/pa7Ua7NgzShLJiypKlJUtatbWtKtLSkokqpZKqkpSrSlLSlKtVFklVFrCtRawfKnIaDYxWtmlkqlrJSVxUpayUq1GnQagBgAAAAYADg=="],
      [185760, 46440, "ATz3iLZBHARGwQGoTyAQbxyAUBAx1vNAtYT7+4CbzuhEP1KlFFGIVLok+IKN7tT152A73jgZO6Bl7oHfiB3wE4AIAS7gEoASASiAiBOIE4gTATgAgBKAEgEgEogIgTiBMBMBODToNQBAAAAAQABw"],
      [232200, 46440, "AUg3gLYgLQQHAQG4QE5QC4gC5jQAUZcCILcrqRAhz3Qib8hRecuFaqtNX2rV3HbyAA1PbkABq+eS/LwgAF+XBfTwAADPzQAA1uaAAHRsAAV5MwADo5wADDzyBPugd+IHfgB3+4A7gEu4B3oAd6IHe7oDugT7oHfiB34AT7jToNQBQAAAAUABwA=="],
      [278639, 46440, "AUA3gLYgLYQHYQHIQE5QC4gC6DMAQAAsVkiBR+jliJthlLWqB4ZbWpErd+Q11e47+QAGp92QAHF9uS/LwgAF+XBfTwAADPzQAA1uaAAHRsAAV5MwADo5wADDzyAA1eeQAHTtAAX0wA7/cAdwCXcA70AO9EDvd0B3QJ90DvxA78AJ9xp0GoAwAAAAMAA4"],
      [325079, 46440, "AUg3gLYgLQQHAQG4QE5QC4gC5jQAUZcCILcrqRAhz3Qib8hRecuFaqtNX2rV3HbyAA1PbkABq+eS/LwgAF+XBfTwAADPzQAA1uaAAHRsAAV5MwADo5wADDzyBPugd+IHfgB3+4A7gEu4B3oAd6IHe7oDugT7oHfiB34AT7jToNQBwAAAAcABwA=="],
    ],
  },
];

function bytes(b64: string): Uint8Array {
  const text = atob(b64);
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) out[i] = text.charCodeAt(i);
  return out;
}

function digest(data: AudioData): string {
  const parts: string[] = [];
  const frames = data.numberOfFrames;
  for (let c = 0; c < data.numberOfChannels; c++) {
    const ch = new Float32Array(frames);
    data.copyTo(ch, { planeIndex: c, format: "f32-planar" });
    let sum = 0;
    let squares = 0;
    for (let i = 0; i < frames; i++) {
      sum += ch[i]!;
      squares += ch[i]! * ch[i]!;
    }
    parts.push(`${sum} ${squares} ${ch[0]} ${ch[frames >> 1]} ${ch[frames - 1]}`);
  }
  return parts.join(" | ");
}

for (const s of STREAMS) {
  const outputs: AudioData[] = [];
  const decoder = new AudioDecoder({
    output: (d: AudioData) => { outputs.push(d); },
    error: (e: DOMException) => { console.log(s.label, "error", e.name, e.message); },
  });
  const config: AudioDecoderConfig = { codec: s.codec, sampleRate: s.rate, numberOfChannels: s.channels };
  if (s.description !== null) config.description = bytes(s.description);
  console.log(s.label, "supported", (await AudioDecoder.isConfigSupported(config)).supported);
  decoder.configure(config);
  for (const [timestamp, duration, data] of s.packets) {
    decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, duration, data: bytes(data) }));
  }
  await decoder.flush().catch((e: DOMException) => console.log(s.label, "flush", e.name, e.message));
  console.log(s.label, "outputs", outputs.length);
  for (const d of outputs) {
    console.log(s.label, d.format, d.sampleRate, d.numberOfFrames, d.numberOfChannels, d.timestamp, d.duration, digest(d));
    d.close();
  }
  if (decoder.state !== "closed") decoder.close();
}
console.log("decode_he_aac: ok");
