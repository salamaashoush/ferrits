// WebCodecs over AAC LC: raw access units from MP4 behind their
// AudioSpecificConfig, and ADTS frames with no description.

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
    label: "lc",
    codec: "mp4a.40.2",
    rate: 44100,
    channels: 2,
    description: "EhBW5QA=",
    packets: [
      [-23220, 23220, "3ABMYXZjNjMuMS4xMDEAQlSeBv/4AAS1nozN16jutePxIlBJaSzykXIkQDMWkcxZhzFsX3aVQykCWDE0vlsfS/R8HL6jyLqu3bTlWJsVLJPraNbNW3b4YY4Y4YyTSTSM7Ozs7Ozs7Ozs7Ozs7Ozs7Ozs7Ozs7Ozs7Ozs7Ozs7Ozs7OzsKS1ooos8OvUyt5rXUzVBJaS480kkkQQK6mvFUnBVWudTdE7v46MmgnRXONHcts0MSmWJFkjHNWx7ssfpHhw4HSJYAAAA4A=="],
      [0, 23220, "IUxshgeoXAAgWZbdZLyyXlkvH+n+Pb2thcXq67/+P9Onmea1ev6//t/p54nGr1c/r/+H8+eOta1fECDGNRQbOqyFrXz5BI4PgxITCWNyJA0Q+kQ+nyGuIgPp9Pl8nngPlEB9PpliAA+n0+nyIgB9Pp9AogB9Pp9FIyhgA+mtvnyrcsba+gkeoy8GvEtHbBCEM5g98g9OrjF9Of5fID6PfL5AfTz+Xy+QA+jz3y+XyAHn9Of5fL5AI5/Nk3GFQADywsmaES6fONRRQBQaijooMZdG6NMczMJqyN3WRvEj8sjf1kr+fb/Pt5tu3d6d//H+nXF8+wv3/+v+fPGsEnP+v6+eLlQAf42MdgybFI73BztOIYDF/bifCNQPdrj/PWb/5fz92sfL5PMAlOoQxezlkxDEzMnVCNPjEIwaotUWqP89WwSaIirjap55/obg"],
      [23220, 23220, "IXqLAV/8AAETZ6ORRNsW8/T7T7+dTzcM1VmSHtJJIiSLoJF+RjHSPMP6XEeYXb6rkAES7yxb6rKq0G1nccPI2Vams2KOGNNjxWs677+8L/x8GGf3DwxAAAERbmORNcItC5y/t4/j9/i/vnXPGaqzJD2ki5GqS9AgW4uYftv3H/i3+kYx3DTvFOIRtzVTX2bmri7FvsuzYaJPNs0zFcWpp1DsTU1NX//JgLY44+bwmR68MMMHFqcccZmQnwwwdwf+Pgzvv7k/8fBk+/uQ+CIALOA="],
      [46440, 23220, "ISqIA4pgAAEZbKIxELsWZnj9vb8fWe2W1TW5cyreMlmqtKvLQZg0hpDuDjT1jsjtTQOdJdKqrCTYmYCBBYADAAfMECA9Iv034nmPMdNv4TScxGInGih23n27du3g8+zx8fHxzGMsssoQ7M88/1Bgf/z/h7YgAALQ8PPuAAABaHh7cDb2IhtWIdK/Nc9ft+3+H49su6ksRdvaS6urqZkczTTDKJA5hkcf8444YIwtjSE8Txoxwp+yq2DDPuHdGjLY4vxf+P6/o+Yz5iBg0fTbrGdk8WxbEUdCwVPAL5eqdM1EoylCMssv19sQoPDw/MQAAAAAKHh594AAAUPDwE+A"],
      [69660, 23220, "IUzY/3/IGQAAS1mknImyzHmsh0kdYeuvg1w1d3//a4/Uce2a1f/9j4/UHZepBX2VzLfdVKz8CED7tKz0oBGGJUlPokGeYGd5pgY27nJgYGCQl3JZu7hIScBgYGd3OBMwMDEndwk40DIjcx60Xu1YIKGAggXr2N8HIPB6zFPNhupEKXdn8vOfy/kH8v5B/L+QP5fy/kB/L+Xqpe4/l/LL7dUMA/l6v5R6wNh12AH4jF1iHhVyk0KN4wZ9Hnpa2c62WQ35aaCvOsPXXwa42H/jj9Scec1H/bn/ANOqQZm4sU5fbcNqFmJKqg6zGpKODNl8Za3SWt0npJrOk9JNY3ONFLBwN/z76xQP0HpEz0D4NmxGJNq1E2qBsHtumIszwYj/GjtxrpPZs4A="],
      [92880, 7120, "IUDaRgjBwA=="],
    ],
  },
  {
    label: "adts",
    codec: "mp4a.40.2",
    rate: 48000,
    channels: 1,
    description: null,
    packets: [
      [0, 21333, "//FMQCFf/NwATGF2YzYzLjEuMTAxAAIsqVvpbEIWpPHP3yNXctVZesrVSpkTk9ZEAErUQjGtkrlEjYwBKBMI3KpPLZqsqBFGRlbESbGtaHJrZWXWo6KFk0WBBwEmTh2arKxqlPkIV2l//sBBYwM6jqYuQQ1MP9LYwPsv57xXzrrnmL0nq3QeGxNystyznXspyrG4rovHui7Vwu3WG5WW5TtajY59bPra42Ks1qw007TNX6Njn1s+tqVs+v0a/NYZq/KVS1UtNLTS1cpXKVxlcpVLTS01JNJNJNJNJNJNJNJNJNJNJNJRJNJNJNU1TSTSUPRJRJNVNU1TVUPM9EUUUUUUUUUUUUUUUXA="],
      [21333, 21333, "//FMQB4f/AEqmNrLXdVTizETiy0LaT4k06Lu9X/2/n8SxetX//d+vx0JfE1//b6/mWvV6nQ/EUMXU0jOzs7On4hrYrx0uqsRodxWjNlkruVlU61NFOI5qxNFAtlP9WBppv+T8ZBgZbhISDEncJCQYGU7uEhISDEnd3CQlKDEiS3cJCQkGN0Hd3cJCQlqdQv+YNTSgJMgutKoikQ62dk0sCOtxsmqgXNaotXbv6sDf1YGycGBgYGdwY2DAzu4MDRAwMSd3BgYGBgZE7uDGwYGJEntdwY2bNgxsln925M2D9OE1Uz0UUUUbqNZtdGugy+A"],
      [42667, 21333, "//FMQBGf/AEW9S2EzRELQiHQiLRiLQiN9v23++nnr5+H54Wu0uW9Zqal3Wk8rrdiBdvRln5i8C/gzn8jxb67xbisVxV0pIyTJranp1JjUrS0+4Hx8Ae/uB8fBh7+4Hx8Ae/uB8fAT7+5Bef3A+Phg9/cBi8J5sB5P4xZcBiiBT+J5vEYoksgRABIC7g="],
      [64000, 21333, "//FMQBQf/AEgNS3QvQoLXH9uf+/EcOrq9zn43a5KdnN6SIWSoMcaLvftw3MdZEZVmORvYK/1vHFkQPVdKWRHfJerNkYfyXujZGe7LpSqJHsuwKosO3uLS7t7i0uy0CE8/YZmzt9hEpx5ESnHoRKcehEpx6BFOPQiU49CJTj0L1OPQiU49CJTj0L13foPNvsPNvsPN0kaRGkRpAdIjSI0nA=="],
      [85333, 21333, "//FMQBrf/AEgNS20WEEbUEHQs/bf8+ZvT2yJUuskRO5IPBERqDOriLwZWWSaDPOVQeu1TkIlBBzqmpTZCJRQt+6F8S4lv3QuQi0UO6RUCDxLiW/dg8zbC37oXtWtcToPFa1xOg5K1ZGlyVqyNLsVq2G05K1bHN2Vdsa2lGoxaUajFpRqMWlGoxaUajFpFUSaT9F6k/RepP0XqT7LzT7LzT7LzT7LzT7LzT7L2bRm0ZtGbRm0ZtGbRm0ZtGbRm0ZtGbRm0ZtGbRm0NwtwtwtwtwmIxGI0PA=="],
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
console.log("decode_aac: ok");
