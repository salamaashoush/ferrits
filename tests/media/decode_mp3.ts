// WebCodecs over MP3: stereo from LAME in MP4, a frame a chunk, where the
// first chunk's negative timestamp is clamped to zero. Chrome decodes MP3 with
// Symphonia and this with dr_mp3, whose samples differ in the seventh decimal
// place, and a sum over a frame's squares carries that into the sixth.
// tolerance: 5e-6

const CODEC = "mp3";
const RATE = 44100;
const CHANNELS = 2;
const DESCRIPTION = null;
const PACKETS: [number, number, string][] = [
  [-25057, 26122, "//twZAAAAe8J0JU8IAQpIPm6p4wBCeyBUbmVAAEuCal3NTACG//Ac4OcJGS9TBwAGgBABgBviHi5k7OtRs7+OAEAQBAMQfD+oEHZc/yG7l+kMcBv0ghwGf0ghwGf4Y5f3dIAABqYAAAELQtIBwAJAAQAPBiEjAAgAYBuEsUEQEATB8H3pggGOD/KHACANtQKBAMBgKBgAAAFVgrhQDK1KITDRVUUPZpiZ1OtqaZBiiPLfVqvAGgCfACiCBu/EUQj0e/5EIoRRCPf/HpEPh8Cv4SBoSnf1A0JToNAEAaXgMCAMCAQCgADAQ0KSrAXhPoChx7CRfcYVo+GweKSC8M0BUSfSEasM3ABkBxV5NImv5MmReL3rBX8KgqIvzw3/WCqgqv////UMAcAOzAHgDswJwC5MAQAnjARwA=="],
  [1066, 26122, "//tyRAmI8hYIRAd8AAA/AVjA7wgABywdJ+x7AmDuBSJBr3BI4DLaVgMyPYVHMK4BuTBSAOcwJMC8MCpApDAuQIowDEAqgafh0Fnfd6/V/Jf//Wu1D0wFACxkAIwDQQDB/B0MBcDwxMTFT/JB8MrsewxIhUTBADNMEoDIBADGAqAgqK25M6GFf/////////////+oDWEt0kbbjawhZc4YMEcIUyZkqzJXCFMEgB46tAISygFiqeWA4HjlHCjOv2/yVHfpu/T/o/3L/R/0CgEUJGBVmUoGBmFCYOAxxi76SnUG8odbtJr1an1jCeiEwKRY0IEm1+OvDkoriv//////////d9P/u29tMYjgxwUTKaGNKRUwWkNyMnIbIjJhw14wUoDtNHMjFh81NCNslTRCESAn5lzt3O+Nd/8="],
  [27188, 26122, "//twRBkI8fcIQ4Of2JBGQVhwc/0gB3wfH6z7ImEbhWHBz/SAb92m79Pu+n9Xur//0mDAaYRCRhwRmNSEZmRZum7GGkGo5soA8EcrFuFDUNtFSNtijMTwuMFgNAwBJgtena1LkEf+v/9THss////9/s/9nvkF6coC8YZGiCnILlmcgePZhIB0Ghq9EaDQdRhJgintMaCxmpmZgWQh/AHCevVl9HX7iFf1o+z/xlP/t9X//5RKAwmATFgaMpjs0wdjncdMQQI3Dd6hTk8+Xg0CXY1XXo0DLkwcDQEgahMWm0h/5fOdF/+n6P+y30+v/+h39NP7v75FcYl8DgAAwhaTKcMMLMSWMoxNjyMI4Y00P8pzQiGFMIEGAzCy2xrGnLgAom1tBur179HkP1P/O/+7/f//5P/av/oaCQ=="],
  [53311, 26122, "//tyRB+I8e8HxtNeyJA8oUiAc90gB1whK/XQgCE8hWICvpAABAwGxgaAkwmCl4Yf65gkfPGGZH2ZNMIZaDkcUgeEfkLFqPBsRAKuJzH7ldQW/93////Z////+nX3d/7gRYXTWWWCUrzAQDgAIjCQZDl7Hzg09THkSzDMCwKCpgeBZgaBa57fagYZsxVvu3f7Puzn/93ahv9X8uYAIAMGASAAxgBoAyYA6A7mBrgSZgQAE8YCiU/GxwiW5iP4PmYCKDOmBsgmICCtzAJwCUGADgKAHEwF5ws6Pw/9P0/9v/////6P1/8WFPlqaIQttsFosFotFotFAAhoLPImATCGYILxTxhJjxDKvc2+axAcJLXZeAXhlty7xS4jwgg5pSHO8nCfeTRiXS79k3MC4ZF4mjE1/QL5fTLiBio="],
  [79433, 26122, "//twZCgAAx4r2G5mAARio6kgzzwABygjM7zBgDCjhl3DnpAAdX/QNw+clQkDX8oGBKEga/g+BLyYCcwzDgDAyBkMB0/QwAgDDCDCUMwE+Uw5AQTZbMGMT8KwLBemAIA6PA3toDgXy6Y8Aywb8BEIRpXf9CDLZ1dBVv/8dk11bCfMX//3TV7wXr0GuDgYB8K/SCBfERU7/wat/QE3JI5ZJZZLssZPMmMR0AEWSsIxautPVrgVDRZ5YGtnBXljwiDqwVWCtX/8RcqdXiKz//+WPcS9T1IoSYHMEiFyQqGnTRLcTonR1Rq4TyHMAMAINNWhDQlBV07wag1KnSrpGkxBTUU0LjCqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqg=="],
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

async function run(label: string, description: string | null): Promise<void> {
  const outputs: AudioData[] = [];
  const decoder = new AudioDecoder({
    output: (d: AudioData) => { outputs.push(d); },
    error: (e: DOMException) => { console.log(label, "error", e.name, e.message); },
  });
  const config: AudioDecoderConfig = { codec: CODEC, sampleRate: RATE, numberOfChannels: CHANNELS };
  if (description !== null) config.description = bytes(description);
  const support = await AudioDecoder.isConfigSupported(config);
  console.log(label, "supported", support.supported);
  decoder.configure(config);
  for (const [timestamp, duration, data] of PACKETS) {
    decoder.decode(new EncodedAudioChunk({ type: "key", timestamp, duration, data: bytes(data) }));
  }
  await decoder.flush();
  console.log(label, "outputs", outputs.length, "state", decoder.state);
  for (const d of outputs) {
    console.log(label, d.format, d.sampleRate, d.numberOfFrames, d.numberOfChannels, d.timestamp, d.duration, digest(d));
    d.close();
  }
  decoder.close();
}

await run("with description", DESCRIPTION);
await run("without", null);
console.log("decode_mp3: ok");
