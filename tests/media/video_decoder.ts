// `VideoDecoder`: which codec strings a page supports and what the support
// answer copies of the configuration, what `isConfigSupported` rejects and
// `configure` closes the decoder for, the key frame a decode after a
// configure or a flush has to be, what a bad chunk does, and the aspect,
// turn and colour a configuration gives the frames.

function b64(s: string): Uint8Array { const bin = atob(s); const out = new Uint8Array(bin.length); for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i); return out; }
function frames(ivf: Uint8Array): Uint8Array[] {
  const view = new DataView(ivf.buffer, ivf.byteOffset, ivf.byteLength);
  const out: Uint8Array[] = [];
  let at = view.getUint16(6, true);
  while (at + 12 <= ivf.length) { const size = view.getUint32(at, true); out.push(ivf.subarray(at + 12, at + 12 + size)); at += 12 + size; }
  return out;
}
async function tryIt(label: string, f: () => Promise<VideoDecoderSupport>): Promise<void> {
  let sync = true;
  try { const p = f(); sync = false; await p; console.log(label, "ok"); } catch (e) { const err = e as Error; console.log(label, sync ? "threw" : "rejected", err.name, err.message); }
}
function show(c: VideoDecoderConfig): string {
  const parts: string[] = [`codec=${c.codec}`];
  if (c.codedHeight !== undefined) parts.push(`codedHeight=${c.codedHeight}`);
  if (c.codedWidth !== undefined) parts.push(`codedWidth=${c.codedWidth}`);
  if (c.colorSpace !== undefined) parts.push(`colorSpace=${JSON.stringify(c.colorSpace)}`);
  if (c.description !== undefined) parts.push(`description=${(c.description as ArrayBuffer).byteLength}`);
  if (c.displayAspectHeight !== undefined) parts.push(`displayAspectHeight=${c.displayAspectHeight}`);
  if (c.displayAspectWidth !== undefined) parts.push(`displayAspectWidth=${c.displayAspectWidth}`);
  if (c.flip !== undefined) parts.push(`flip=${c.flip}`);
  if (c.hardwareAcceleration !== undefined) parts.push(`hardwareAcceleration=${c.hardwareAcceleration}`);
  if (c.optimizeForLatency !== undefined) parts.push(`optimizeForLatency=${c.optimizeForLatency}`);
  if (c.rotation !== undefined) parts.push(`rotation=${c.rotation}`);
  return parts.join(",");
}
const VP9 = frames(b64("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"));
const AV1 = frames(b64("REtJRgAAIABBVjAxQAAwAAoAAAABAAAACAAAAAAAAACOAgAAAAAAAAAAAAASAAoKAAAAAq/3m18gCDL9BBQAIAAA26MwIj4e3Ja/Tp72OgUShIe4FsY6oEg16Y8H31q1WA7TVCwac3vN/KQGC9F0fA0WIyUU9zBDWZyTUumqlXydubF8OCydy98yFYFKivllJFNsZ//eoHhkN6jM1DovT5CtPJDcCKAvk+6QJ9ER9N2lLbxahSSoOh64r3mm/8kt23f0Ja4w/Ijd7Q077Pl5ZtGWSGcGK+WiiUTauif1UGctglQ1/Bu8gZm/qvc4Q82hYJimsqtk22mVAn5IkEIRBbpX9EStNdGvIclDz4EetwMXaYezQwaAowqn3I3rJ2ppWoKPCM3tYU47FFVl29NPl/UXv8tJbQ/y8Wsxei6XDWHk3zJxn4qWZbNV3GSBnm1vagqpe82pHODGAuiBzNwJ8qYhSxw64/cmnkFrfdVrTjboISkRKyfaxzt027oCintOPrmqeHS+KGikOg4J/JW+2Jx2aex1EplilAs78W8KsxerOETq8uU4A7SwsLsIqraSDq4mybL5SyCh7+gGkSMXa2OVhVJj3Tt6jroK5bRgXQGXvHugHTgcaEqSPGtG0g7EBvibln18UKoTbJZ6ErLMrpGNoTg62m2I2ZInF6k2WPEKPQZghvtuCUw1IE78wGl+TYF023MgldaOykE1OPMvQI0Rc4HX40AfPSGoGt/s4c8Ha0TqwCThYMwi9PpjOYSLCexOKi08xWYVOEVl/0ubm7VidBRpABSX4gsD21HAwFACimuB4W5ZNPeDljgOJEVcKYmg21ftHO497WI8ihSh6WJQISr2yA3l4HzF4U4p4j+vzC6+kD5i/oTIO8qRi55OXfSpFB8/DNQG367ITF84VqhQgfTNdC+7+YDEAAAAAQAAAAAAAAASADKMASEB8CAAABGgYAAAgAAoAN2aBuTB72hHQS5EMDkzlBy/////9k3VuYvo0UJbSG5JQWgjfAznOVUXxPLdtIWTQgG8tPUCRuxOur20y7IqP0bvC+RXVEhajcO9ajR58MzYeuHMRcg25wZr1pxkM1YW01Dc0jYtp1FPd8bODp/7VOFAqjhd6+GXOVQh2AdwMjEyAeCAACAjQUAAAQBAEADdON8076glcVtE7KJCxc/+s2Z9nwaYv3K0f5PtIJjwMBUwZAAAAAIAAAAAAAAAEgAyYDICAQQAAKNBQBBAABAAEQDduYuP464wguVUHHM5LMiKHKRkUFJ01aQ4D3luXcI8m3hiy+9POAMvgsXw+OorIsIk0pJjUsKvxsLikQwHINM9e084I00QW0YwLT7PGs0PPhUAAAADAAAAAAAAABIAMhEyAwAGgACjQcAQQAAQAAEAkYACAAAEAAAAAAAAABIACgoAAAACr/ebXyAIMu8EFAAgAADdNQ2icIQoJ1JCbuElv+w9EXK6P0PE/hFQj0bFXyQo5gfargbRpa5oKxbJzxkyf63T9ulv6k2iFB5Y29/JlXiOi5rZXG/ba5jnxWw5FFXHo3VZukkpN+Bg8cQiMcN+80mrtKgsM+HL3XfejylpmG2RWLuRNEgpus99Xu6DnKQqHSbeCx0TVi7PvNPCObsEllIMCiNeprPds0XopftkCa4/kucivQ/4XzIBylan6LUgSgJ2IlAzHhRjfu56n3z2gJooIXCNcyPXfUDZuRyaSNeqcDNB4OLGOHdubVQXT+Oz0HppaI2pnEGEnhL6H32day/j9aVdckGmF/GSmwDp3uXIUihs/7Lts2uPLs581e8Nv/8anOye0pYcAMQfZJqiNpT93B4+SuD0n0zQvzZGv9oK9qJ836dAc+xBrTR81HwrOGMKEUN79QK1scSrwL/HBxcwUan0hM+WAd6g8xG+RezMHp/w2oEImSjFYOAs374u7bXOYOyzwLxLBRk86Ci/9XVDhJWknhxoUXoXPKt6ESetZSPcpWhibKshPnuhwXXQQOX/SV2eA3vOI14mC/14WPaCFZAYqoD1r12YagU/ugSZbt9AvwkBjiF/qdFo8WH/xCfHqdeDqEhU69Bj/+nawGwnzbAgSiGfKDVqdxwxXRifvMFeTEZHca02EBfNYRr31y07UP+C7cG+loGznw+sfh7Zqkjxq7eAbRAr8l/aOPiXHb9UXSFso2bJYYhyzzE2hF3Ia2tY+vgTlS86saSpiD2nYu8U79JZUEwMcFchfkbNA1QU1Ikbkl81mTWf+EyB4oxYPHAQQK71HIDhAAAABQAAAAAAAAASADKRASEB8CAAABGgIAAAgAAoACRtCUVv74q/lNdkoZy/qWA+5hHh/OkcHiiORDKaYTGsMdLv5h4+pPtAAAC/GtnCLbbldhbbbbbbbbcrwwMgdtaRSmiHxxQAmrglv//9lno6w7+g2tiAgeZl7Eph2RfwrA11t9KG0ePE+ceYqCWsXi4b3ScSFqdsADzMPJRr2on2NEgySTIB4IAAICNAwAABAAAQALnTvM0ftodKakuiYtF3+aHmcbCfdJYBfnZaLnqEPfjfbaA1NJ9RVjd0FQUTeis+6nFzUAhg3RylRfAfAAAABgAAAAAAAAASADIbMgIBBAAAo0DAAAEAABAA3hJHvuibVZi9oOFWFAAAAAcAAAAAAAAAEgAyEDIDAAaAAKNBgAABAAAQAJM="));
const codecs = ["vp8", "vp8.0", "vp9", "vp9.0", "vp09.00.10.08", "vp09.01.10.08", "vp09.02.10.10", "vp09.03.10.12", "vp09.00.10.08.01.01.01.01.00",
  "vp09.00.10.08.01.09.16.09.00", "vp09.00.10.08.00", "vp09.00.99.08", "vp09.00.10.09", "vp09.4.10.08", "VP8", " vp8", "vp8 ",
  "av01.0.04M.08", "av01.0.04M.10", "av01.1.04M.08", "av01.2.04M.12", "av01.0.04H.08", "av01.0.4M.08", "av01.0.04M.8", "av01.0.04M.08.0.110.01.01.01.0",
  "av01.0.04M.08.1.110.01.01.01.0", "av01.0.04M.08.0.110.09.16.09.0",
  "avc1", "avc1.4200", "hev1.1.6.L93.B0", "hvc1.1.6.L93.B0",
  "theora", "mp4v.20.8", "vp10", "", "  "];
for (const codec of codecs) {
  try {
    const s = await VideoDecoder.isConfigSupported({ codec });
    console.log("support", JSON.stringify(codec), s.supported, show(s.config));
  } catch (e) { const err = e as Error; console.log("support", JSON.stringify(codec), err.name, err.message); }
}
const full = await VideoDecoder.isConfigSupported({ codec: "vp8", codedWidth: 64, codedHeight: 48, displayAspectWidth: 4, displayAspectHeight: 3,
  colorSpace: { primaries: "bt709" }, hardwareAcceleration: "prefer-software", optimizeForLatency: true, rotation: 90, flip: true, description: new Uint8Array([1, 2]) });
console.log("full", show(full.config), full.config.description instanceof ArrayBuffer, full.supported);
const hw = await VideoDecoder.isConfigSupported({ codec: "vp8", hardwareAcceleration: "prefer-hardware" });
console.log("hw", hw.supported);
await tryIt("coded w only", () => VideoDecoder.isConfigSupported({ codec: "vp8", codedWidth: 4 }));
await tryIt("coded h only", () => VideoDecoder.isConfigSupported({ codec: "vp8", codedHeight: 4 }));
await tryIt("coded zero", () => VideoDecoder.isConfigSupported({ codec: "vp8", codedWidth: 0, codedHeight: 4 }));
await tryIt("aspect w only", () => VideoDecoder.isConfigSupported({ codec: "vp8", displayAspectWidth: 4 }));
await tryIt("aspect zero", () => VideoDecoder.isConfigSupported({ codec: "vp8", displayAspectWidth: 4, displayAspectHeight: 0 }));
await tryIt("coded neg", () => VideoDecoder.isConfigSupported({ codec: "vp8", codedWidth: -1, codedHeight: 4 }));
await tryIt("rotation nan", () => VideoDecoder.isConfigSupported({ codec: "vp8", rotation: NaN }));
async function configureAndSee(label: string, config: VideoDecoderConfig, chunks: Uint8Array[], types: EncodedVideoChunkType[]): Promise<void> {
  const out: string[] = [];
  const d = new VideoDecoder({ output: (f) => { out.push(`frame ${f.timestamp} ${f.displayWidth}x${f.displayHeight} ${f.rotation} ${f.flip}`); f.close(); }, error: (e) => out.push(`error ${e.name} ${e.message}`) });
  try { d.configure(config); } catch (e) { const err = e as Error; out.push(`configure ${err.name} ${err.message}`); }
  for (let i = 0; i < chunks.length; i++) {
    try { d.decode(new EncodedVideoChunk({ type: types[i]!, timestamp: i * 1000, data: chunks[i]! })); } catch (e) { const err = e as Error; out.push(`decode ${i} ${err.name} ${err.message}`); }
  }
  try { await d.flush(); out.push("flushed " + d.state); } catch (e) { const err = e as Error; out.push(`flush ${err.name} ${err.message}`); }
  console.log(label, d.state, out.join(" | "));
}
await configureAndSee("theora", { codec: "theora" }, [], []);
await configureAndSee("hevc", { codec: "hev1.1.6.L93.B0" }, [], []);
await configureAndSee("unknown", { codec: "vp10" }, [], []);
await configureAndSee("ambiguous", { codec: "vp9" }, [], []);
await configureAndSee("delta first", { codec: "vp09.00.10.08" }, [VP9[1]!], ["delta"]);
await configureAndSee("fake key", { codec: "vp09.00.10.08" }, [VP9[1]!], ["key"]);
await configureAndSee("av1 fake key", { codec: "av01.0.04M.08" }, [AV1[1]!], ["key"]);
await configureAndSee("vp9 junk", { codec: "vp09.00.10.08" }, [VP9[0]!, new Uint8Array([1, 2, 3])], ["key", "delta"]);
await configureAndSee("av1 junk", { codec: "av01.0.04M.08" }, [AV1[0]!, new Uint8Array([1, 2, 3])], ["key", "delta"]);
await configureAndSee("empty", { codec: "vp8" }, [new Uint8Array(0)], ["key"]);
await configureAndSee("wrong codec", { codec: "vp8" }, [VP9[0]!], ["key"]);
await configureAndSee("aspect", { codec: "vp09.00.10.08", displayAspectWidth: 16, displayAspectHeight: 9 }, [VP9[0]!], ["key"]);
await configureAndSee("rotated", { codec: "vp09.00.10.08", rotation: 90, flip: true }, [VP9[0]!], ["key"]);
await configureAndSee("colour", { codec: "vp09.00.10.08", colorSpace: { primaries: "bt470bg", transfer: "smpte170m", matrix: "bt470bg", fullRange: true } }, [VP9[0]!], ["key"]);
console.log("video_decoder: ok");
