// VP8 and VP9 through libvpx as a page decodes them: FFmpeg's libvpx
// encodes of a test pattern at an even and an odd size, VP9 in 4:4:4 and
// at ten bits, and with its colour space in the bitstream and in the
// configuration. Every decoded frame is compared byte for byte, VP9's at the
// coded width libvpx's stride makes it.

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
    label: "vp8",
    codec: "vp8",
    gop: 4,
    ivf:
      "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" +
      "z2d+gAA=",
  },
  {
    label: "vp8 odd",
    codec: "vp8",
    gop: 3,
    ivf:
      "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",
  },
  {
    label: "vp9",
    codec: "vp09.00.10.08",
    gop: 4,
    ivf:
      "REtJRgAAIABWUDkwQAAwAAoAAAABAAAACAAAAAAAAACoBAAAAAAAAAAAAACCSYNCAAPwAvYEOCQcGEIAAxB8sXp/TYm6R6v2D1nqPRev" +
      "6f0bRd2PfzQL9/z/kfn0f6bpu6/TaM9X6bdPp7se+wAAf8OZzljCKjN7Piskr+Shhyl9InY1PpxTyWVBU9/yCglGrM/cx3J586VP/RaU" +
      "AxxcGHX+czvJ4yb2GNXVULhIzkQP5y6IrFuKnQlSmmkpe41H/d37zzwUHSUEFLhSFTCY6xkJZIU/KW7i+fZqQX7pneGZ1u22ZAsxKS5c" +
      "odW0dUdMZHWdoDqz7+rRE9MVVE4BpjiYW7JeLnysBUVf4T3J/R7+oMgcJ6fyH/8y68I2xhKKLh//9uutlzJOszRwstN5pZwqbL7z7RJD" +
      "UjSwS/niXDYYCXxryRLLKsn0CA7nvb4ikwHVEKsOUfw/yi5HGqTjqk2yUFl+QbAI1hK0YehBqzaXM9vzTi+xCEm8Qbj5KdkpJURrbtY/" +
      "74XGVe/0SnPSdU4wNeUcdfn4U1wb5gJ3JSV+YOBHK75z6zTQ6DKzirZAnRKsDAhXWtha5H8/9x/SUvbIKYiSV4MTSkK4jK7Z78A3Qdf9" +
      "tt5vEC6PmDGDRKeAd20/oaL4RtHgnYWMzuVR6GasdPuVSI+EbQ+JktTzS3g613taB2SUiRuXgVy+7937zdq3AZyapn/jwM4LL/keeI5/" +
      "78oqxHnAsEOdODuA15qSxmVIISP6zVisLfdosxncp4BeYaZu3/mbBRrHaGtWcx9amyWn9AmXe4YweCLj+7YjpCHXEkoEHGcFNEynqkmv" +
      "z+Ks9Krp3xkQlKDbzX5Hrrsj+zJzqIkpBViaovlq3e//+uYv/5Nv9plq/1xr/H3/+ahR47sg3t3p///pmHMjf6JWlP9OjP//tstsC6RU" +
      "jwd+BKFswyYfExmb/ACyi7CySDiZLbMS0DCA+GICMd8+Vy9xa19aEGMPSbCY/TV+q3Rq/soa1ZoKHEjqfM9vuJRhJEFMiaNmk0zzhqVE" +
      "qO1UO5h7HQYdqFcICRK8ZWjfuLQ0OnpS+j8bhrNsh/vn8i1yvrrhmo4d8hpsLrl4URDSqxjtdrBoRBzdR1WQ3Ym09onmeY3Ro5jlrcg2" +
      "0iMUIaJ5juv3zC8yBRf+IsyBMTk5SDnwib4w3ZT2nM+zRQkHPj2eWA/2D/8MrmvotWDK2o4ev8L1kcSNf37q8fsTB3Z67UjOn2M/KgMo" +
      "vqhk0zxBX/5iw/7B/xuz/TD/cD/5Yqjf8ljebH//9WYirPpYXQ9dmUP4HQzbAXyE5cHIaUMwsauhpq1d5icgpPxZzKLGD//sWr/wAOzO" +
      "p3gaC1FuWwoF7qt43sQ7BrAiQ1tQq2IiGhhkiQOXnC0l9pjF6nk1XJywh5Ndlr6pi5vLicPTp/Zx48NVZ0GL+xMsg9SFhF1STPXUOQ17" +
      "jU0dzjW/vpZH8okSh6z/mMJcnqyWh5+HebpPuWk0qDladYLNU3C0cYKXpjeYuLUZlgq1vSCmAxFG6Z7BLYaagyPE+d1X1fp+V395AfDM" +
      "8y06KRWDqtxUfPiErfZlLJjydiV722CpQbJqmJIe/8fY08W64mdYOEJSMijQ6UvhBGxbwSro4NZCl6m0jIVKNSwANgAAAAEAAAAAAAAA" +
      "hgBAkpwYSUAAAwAAAH4MtzrMQfjn///hLYqmEjf2K5fq4ZrkKA//4BX2cVjxpY2547S/eDRAPwAAAAIAAAAAAAAAhgBAkpwYSsAAA3AA" +
      "AH9A3qoFu2//9t0/ZYKalJ0pazITZsP/yUx7SHQBwD0q1+p5SLU7GI4Bct1SeicSts0CNAAAAAMAAAAAAAAAhgBAkpwYScAAA2AAAH24" +
      "/6OWDxijk9CjR66t33HJ2pDJAxCsvd3SUdpNkHKmpeUrJpEOAKIEAAAEAAAAAAAAAIJJg0IAA/AC9gw4JBwYQgADQHyxen94bE3SfWev" +
      "9g9N6L1/T+jaL6Nov1RGUfP7f1r3szOE70vTMPelzrzcD3o5HehWwAB/w+GaEvpZ4LHlMRSel/Ffms+2YZY1EsqQPDyZgqa4F0dO3P5D" +
      "oVgEBRSXUXvvrI5d5PGdg14U/d04NFRkFXsleItHaPhQ0SXhR0yNT1pWJUCStVn932CQVA7uupDciNQGX8y8K+Dj+wuE0Fky1yTr6/4P" +
      "ombG9Hfm4sQsH2/JS4Dn6i4mu5ChvF97IEbQlUcbOz8J8r/rs/hjzHCen8h//MuvCOSktIEln//mnkIWjBIVch1CFerevNm8X0r5MqlO" +
      "AnTeQEWyMni6y8aMP/ry26E2gDue9viKk9AYQc0Ck/Ez56PkCm/h/glKLxQpbInizWZHadsdtO9Zk7yuQaYthJvEG5MM1T58ccse0o2w" +
      "9lXx9gPD1Uiew/pDuhwK0wIBD2ZPF8bKUTRCzyUTb7nUuB10Zz9BWxDyu6q0gIV1rYY3pJ1lkYy+Y+PsSuJm7NfIdDyX/yEXgKCHrBLk" +
      "pe/j+gjbZrD8pvdxALfS1Rejah2fAG0GDwdd6kPjvfRYIN7Uut8it17xCDLg89ai/QBnWH1YKB7jpNSnmFxDyOnF4XuibQqh6nDaqUH8" +
      "/vR6rtPQCF+2cwQeYPFqfPWJQucbQdaWj/py3cFvDb3Z3+f4gv8zYGsY3OXyPKdjt2a3PsC/dBV013/6bBQxziLsYEiaK7wnwCmq2eN9" +
      "9zcqppxWQUijY299mxc4KCggehCJDsuYg5D1V8ISk6//1zF//Jt/tMtX+uNf4+//zUKPHdkG9u9P//9Mw5kb/RK0p/p0Z//9tltgXSKk" +
      "eDnPCSLd1T+vJXZsmr0BKLYCI9P2Ac2RH6nUdzR+l6fZsirCeOxXa4iJVxzb+/vJnEqGPPwrhNRSgnevT8tuu8AWlccM/FC85kA8PuEI" +
      "JYbBtUHPu31lbzxlpErxleFawEmMh+ZEe1xcsjbuA7jft7RUT9HiNggfbziewr+wXhKt6dvW9tEKeBZ8A+zA7zDv6V9ga9X2PVKctcOG" +
      "KEOUi3/vAnLSjYfLGeMFcpLuYWuKDJL/8/t/VQ3AjmaN3JzUgYDbevT9HYO8A1bw/pLNJ2PRZpjYsdRr+/dXj9teEPpMoECd/G+3KlVz" +
      "XWwhvrxG//i3b/nkey/D7lH9S//liqN/yWN5sf//1ZiKs+lhdD12ZQ/gdDNsBfIOZiuEgdEEayYU5e4MpnP91mrGgVd3//2LV/4AHIjU" +
      "7wM3kamAMHVmNng999kJeN5USEDWpEQ0MMkR0lVeUDUn21GmuTEtODT4UegHKqYw+E0PSiLcyZehZU/dPfXNSUKX//Dj5bWbStj09gAt" +
      "n/5xreEU1DexcfQAGQ03ggzFc/pq7q32S7x2xINpnaa3LRuZdZEjtdKrKpTKWs9ykJF5+7n6KI9zPYJbDTUGR4nzuq+6dPyu/vID4Znm" +
      "YFB/8OnyCCA99wjTE/Y3lsvqybfnl1AGyapnVOIPvt3R6V9uFfkri34qgrTn0q2n9uarXC8HFGypzKNbbHHsvAAoAAAABQAAAAAAAACG" +
      "AECSnBhIoAADcAAAf07yIY2skoZkMGr2da6JIDGjLraC24E0u9AAMwAAAAYAAAAAAAAAhgBAkpwYR4AAAwAAAH9nbPCZhad5Gjmd3//x" +
      "KXxZ2Z9dE5Jg/GijKVfHfZIIcQBGyC4ANwAAAAcAAAAAAAAAhgBAkpwYRuAAAwAAAH/dlKRg1Gs9/0eL0QMLc6H6WuLMj9j+dWZKf5+o" +
      "4HNh+n9ZlnRDeVHC4A==",
  },
  {
    label: "vp9 444",
    codec: "vp09.01.10.08",
    gop: 3,
    ivf:
      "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",
  },
  {
    label: "vp9 10-bit",
    codec: "vp09.02.10.10",
    gop: 4,
    ivf:
      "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",
  },
  {
    label: "vp9 colour",
    codec: "vp09.00.10.08",
    gop: 3,
    ivf:
      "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",
  },
  {
    label: "vp9 colour config",
    codec: "vp09.00.10.08",
    gop: 3,
    config: { codec: "vp09.00.10.08", colorSpace: { primaries: "bt470bg", transfer: "smpte170m", matrix: "bt470bg", fullRange: true } },
    ivf:
      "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",
  },
  {
    label: "vp9 partial config",
    codec: "vp09.00.10.08",
    gop: 3,
    config: { codec: "vp09.00.10.08", colorSpace: { primaries: "bt709" } },
    ivf:
      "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",
  },
  {
    label: "vp9 codec colour",
    codec: "vp09.00.10.08.01.05.06.05.01",
    gop: 3,
    ivf:
      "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",
  },
];

for (const s of STREAMS) await run(s);
console.log("decode_vpx: ok");
