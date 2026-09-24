// decodeAudioData over Matroska and WebM, which Chrome demuxes with FFmpeg's
// matroskadec: Opus, Vorbis, FLAC, MP3, the three PCM ids and a WAVEFORMATEX
// under A_MS/ACM; header stripping undone and every other encoding passed
// through as the bytes it is; the four lacings; and what Chrome's
// AudioDiscardHelper makes of a track's CodecDelay and a block's
// DiscardPadding. Each file is decoded at its own rate, so what is compared
// is the container and the codec rather than the resampler.

// From FFmpeg's encoders: 50 ms of 440 Hz Opus in WebM; 70 ms of 300 Hz
// Vorbis at 22050 Hz in WebM, whose CodecDelay is less than its end padding;
// 70 ms of 440 Hz FLAC at 22050 Hz; 100 ms of 620 Hz MP3 at 44.1 kHz, whose
// CodecDelay keeps its end padding; 300 ms of 250 Hz MP3 at 22050 Hz, whose
// delay is longer than a packet; and 150 ms of 450 Hz MP3 muxed with the
// LAME tag's frame as its first packet.
const OPUS = "GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQRChYECGFOAZwEAAAAAAARuEU2bdLpNu4tTq4QVSalmU6yBoU27i1OrhBZUrmtTrIHWTbuMU6uEElTDZ1OsggFMTbuMU6uEHFO7a1OsggRY7AEAAAAAAABZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVSalmsCrXsYMPQkBNgIxMYXZmNjMuMS4xMDFXQYxMYXZmNjMuMS4xMDFEiYhATQAAAAAAABZUrmvxrgEAAAAAAABo14EBc8WI0GHXTjAEKPGcgQAitZyDdW5kiIEAhoZBX09QVVNWqoNjLqBWu4QExLQAg4ECI+ODhAExLQDhkZ+BAbWIQOdwAAAAAABiZIEQVe6BAGOik09wdXNIZWFkAQE4AYC7AAAAAAASVMNn+3Nzn2PAgGfImUWjh0VOQ09ERVJEh4xMYXZmNjMuMS4xMDFzc9ZjwItjxYjQYddOMAQo8WfIoUWjh0VOQ09ERVJEh5RMYXZjNjMuMS4xMDEgbGlib3B1c2fIoUWjiERVUkFUSU9ORIeTMDA6MDA6MDAuMDU4MDAwMDAwAB9DtnVChueBAKNA6YEAAID4cklHJxDkyFt4J4uHMkChqOA1cKukWTAgFGJ5BYv2m9jglkz4qyuUDWMFRE/vdtKao5N9qUsPDGisHahCNjA4dH8huXPvcn0eWYlyNcDMNpp8/w+61LmmmWBglozlS4TNqkR5SjK/2RhsDJ4Q54Wua2GSdMS5dQ5ZPzmqYgzM7Pkohz6aJi3ohz6bBV3qkSmMDW+G2D0lwcMKS5kzUR1NFiibhB8lpqMFGWPsk9RcRUDe/PPut++yq+f3+yMSBM0l9Iq4w6+S4QehUEuTbCnRtVj2kEQhgIKGABQBQ4mvwoMZcowVo0CUgQAVgPiv6R3t2sduSEBEYA8nMG7eAQN3JRGHYVkeceZSF3tnave30UiQfRUAkilMYPCTm36ce7gue1lf9NKDKRu28Opu7iUm3CCXcnJJe48zyych4Ss9j+pqdrDskj0Sx8EdA4yvVsqtfFIifPO/pI87es9Rv8lqJlaUEte2iGLrAEXoUjbhBz4qd/AdZzoO818T7qBA/aFA8YEAKQD4tOYN5IerX0d5u60Gvt8f1tuvqE9+0rfNiLld6VjA/+PwgdwkBsbt6lqZLOffE0ojjI9Y5wKVn297th0Nw15HFJPv4twTAkoQ+mOy9+CEher6FuX7MSkiJgUXg5/XCjtJO3+5t5soWG1Ngg6shqDdQiaZVwwkhqjplxtx8+JHivBycWpR0kL8vC9BVWsZZ+A/amV7aLlXqLkFutNVRv0hucmDhRr7ynylpyFt4lUBQXb26sghtpr46cqCLGKtxxmxJacqUSo/+2eWDc7yoQChyK8Os/5n9FDg1wWbMUB3aJWDURPQnS3suT6nFSybgRF1ooM1Z+AcU7trkbuPs4EAt4r3gQHxggHM8IED";
const VORBIS = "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OcWYe8yx55hzD5JzlDoprXVSWkut1ZpaqzWT0lpprcaQWostxpxbizFnUlosqcVYWooxxZhziy3X0FquKcacU4s5x1qDkrH2XlqrOcWYe4qt55hzMDbHnjtKuZbWei6t9V5zLkLW3ItoLefUag8qxp5zzsHY3IMQreWcauw9xdh77jkY23PwrdbgW81FyJyD0Ln4pnswRtXag8y1CJlzEDroInTwyXiUai6t5Vxa6z3WGnzNOQjRWu4pxt5Ti73XnpuwvQchWss9xdiDijH4mnMwOudiVK3Bx5yDkLUWoXsvSucglKq1B5lrUDLXInTwxeigiy8AAGDAAQAgwIQyUGjIigAgTgCAQcg5pRiESikIoYSUQigpVYxJyJiDkjEnpZRSWggltYoxCJljUjLHpIQSWioltBJKaamU0loopbWWWowptRZDKamFUlorpbSWWqoxtVZjxJiUzDkpmWNSSimtlVJaqxyTkjEoqYOQSikpxVJSi5VzUjLoqHQQSiqpxFRSaa2k0lIppcWSUmwpxVRbi7WGUlosqcRWUmoxtVRbizHXiDEpGXNSMueklFJSK6W0ljknpYOOSuagpJJSa6WkFDPmpHQOSsogo1JSii2lElMopbWSUmylpNZajLWm1FotJbVWUmqxlBJbizHXFktNnZTWSioxhlJaazHmmlqLMZQSWykpxpJKbK3FmltsOYZSWiypxFZKarHVlmNrsebUUo0ptZpbbLnGlFOPtfacWqs1tVRja7HmWFtvtdacOymthVJaKyXFmFqLscVYcygltpJSbKWkGFtsubYWYw+htFhKarGkEmNrMeYYW46ptVpbbLmm1GKttfYcW249pRZri7Hm0lKNNdfeY005FQAAMOAAABBgQhkoNGQlABAFAAAYwxhjEBqlnHNOSoOUc85JyZyDEEJKmXMQQkgpc05CSi1lzkFIqbVQSkqtxRZKSam1FgsAAChwAAAIsEFTYnGAQkNWAgBRAACIMUoxBqExRinnIDTGKMUYhEopxpyTUCnFmHNQMsecg1BK5pxzEEoJIZRSSkohhFJKSakAAIACBwCAABs0JRYHKDRkRQAQBQAAGGOcM84hCp2lzlIkqaPWUWsopRpLjJ3GVnvrudMae225N5RKjanWjmvLudXeaU09txwLAAA7cAAAO7AQCg1ZCQDkAQAQxijFmHPOGYUYc8455wxSjDnnnHOKMeecgxBCxZhzzkEIIXPOOQihhJI55xyEEEronINQSimldM5BCKGUUjrnIIRSSimdcxBKKaWUAgCAChwAAAJsFNmcYCSo0JCVAEAeAABgDELOSWmtYcw5CC3V2DDGHJSUYoucg5BSi7lGzEFIKcagOygptRhs8J2ElFqLOQeTUos1596DSKm1moPOPdVWc8+995xirDXn3nMvAAB3wQEA7MBGkc0JRoIKDVkJAOQBABAIKcWYc84ZpRhzzDnnjFKMMeacc4oxxpxzzkHFGGPOOQchY8w55yCEkDHmnHMQQuiccw5CCCF0zjkHIYQQOueggxBCCJ1zEEIIIYQCAIAKHAAAAmwU2ZxgJKjQkJUAQDgAAAAhhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQuicc84555xzzjnnnHPOOeecc845JwDIt8IBwP/BxhlWks4KR4MLDVkJAIQDAAAKQSilYhBKKSWSTjopnZNQSimRg1JK6aSUUkoJpZRSSgillFJKCB2UUkIppZRSSimllFJKKaWUUjoppZRSSimllMo5KaWTUkoppUTOSSkhlFJKKaWEUkoppZRSSimllFJKKaWUUkoppYQQQgghhBBCCCGEEEIIIYQQQgghhBBCCCGEEEIIIYQQQgghhAIAuBscACASbJxhJemscDS40JCVAEBIAACgFHOOSggplJBSqJiijkIpKaRSSgoRY85J6hyFUFIoqYPKOQilpJRCKiF1zkEHJYWQUgkhlY466CiUUFIqJZTSOSilhBRKSimVkEJIqXSUUigllZRCKiGVUkpIJZUQSgqdpFRKCqmkVFIInXSQQiclpJJKCqmTlFIqJaWUSkoldFJCKimlEEJKqZQQSkgppU5SSamkFEIoIYWUUkolpZJKSiGVVEIJpaSUUiihpFRSSimlklIpAADgwAEAIMAIOsmosggbTbjwABQashIAIAMAQJR01mmnSSIIMUWZJw0pxiC1pCzDEFOSifEUY4w5KEZDDjHklBgXSgihg2I8JpVDylBRubfUOQXFFmN877EXAQAACAIABIQEABggKJgBAAYHCCMHAh0BBA5tAICBCJkJDAqhwUEmADxAREgFAIkJitKFLgghgnQRZPHAhRM3nrjhhA5tEAAAAAAAEADwAQCQUAAREdHMVVhcYGRobHB0eHyAhAQAAAAAAAgAfAAAJCJAREQ0cxUWFxgZGhscHR4fICEBAAAAAAAAAABAQEAAAAAAACAAAABAQBJUw2f9c3OfY8CAZ8iZRaOHRU5DT0RFUkSHjExhdmY2My4xLjEwMXNz2GPAi2PFiOxDCElZEng3Z8ijRaOHRU5DT0RFUkSHlkxhdmM2My4xLjEwMSBsaWJ2b3JiaXNnyKFFo4hEVVJBVElPTkSHkzAwOjAwOjAwLjA4MjAwMDAwMAAfQ7Z1QRXngQCguqG1gQAAAGynoxgudcOvAQBnAGRH3YH1VVpa6IaPHj169OiRm+1m27Zt27Zt27Zt27Zt28ZmIAGbgQygp6GigQAMABqbuj2SplgDSO4S+KXJBICgAACQX/73C14AsIADAJuBEaCnoaKBAB0A/pq63FNDkQEJ6V0C5yYBIAoAAPQdgnQBAFiIDjwAm4EXoLGhrIEANQC+irru0RRrAEh0QGnqAIQoAAApH+tOOinPCIdo/w4AnNuMDJplwQEAm4EXoM+hw4EATAA+6fnsCAAAdg3ms3buBmAzCgBAxt5/cPe1K2RXuFJusH2dTl5cFJ/TPXqd7zmTrMkq8WZ99fPOy3diTdZEKwCbgQZ1ooQBBDH6HFO7a5G7j7OBALeK94EB8YIO7fCBAw==";
const FLAC = "GkXfo6NChoEBQveBAULygQRC84EIQoKIbWF0cm9za2FCh4EEQoWBAhhTgGcBAAAAAAAEwxFNm3TAv4SmvNfQTbuLU6uEFUmpZlOsgaFNu4tTq4QWVK5rU6yB7027jFOrhBJUw2dTrIIBdk27jFOrhBxTu2tTrIIEp+wBAAAAAAAAUwAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAFUmpZsm/hDCI1iYq17GDD0JATYCMTGF2ZjYzLjEuMTAxV0GMTGF2ZjYzLjEuMTAxc6SQlxDqvVPvjx024BfOZiP3zESJiEBRgAAAAAAAFlSua0CBv4Rsf3FGrgEAAAAAAABy14EBc8WIH0A4KMQxJAucgQAitZyDdW5kiIEAhoZBX0ZMQUODgQIj44OEAsSd5eGRn4EBtYhA1YiAAAAAAGJkgRBV7oEAY6KqZkxhQ4AAACIEAAQAAAD8AAGPBWIg8AAABghquO+tcgbfug9DhqAkhxxTElTDZ/6/hE5P/pFzc59jwIBnyJlFo4dFTkNPREVSRIeMTGF2ZjYzLjEuMTAxc3PTY8CLY8WIH0A4KMQxJAtnyJ5Fo4dFTkNPREVSRIeRTGF2YzYzLjEuMTAxIGZsYWNnyKFFo4hEVVJBVElPTkSHkzAwOjAwOjAwLjA3MDAwMDAwMAAfQ7Z1Qqi/hHiw/o/ngQCjQZOBAACA//imCAAXTgAAAf8D+AXgB7AJYgruDE7mKdm9XhfMCuAJP2thuT6ngAQpJMLDIU4UM0KFJzQiESaEQpKEpJkIgFChMmZhEJYaQiSU8kmTCkzAggFDk5oecpTTOGhKGUOElCSgUKUMkiBShpLCJKTSaFJkmUOFJhKBEKFCkKhNChEPAiZQyklAsmTJmgWFkyhzmYUMzMKEKShwpJoGkIh4WSwIgRDkLCcOFCTwocKZMoaQiFPDmFgRAzOFAiQoclJQ+UOfDykkQKFChgWBYGUMKFCnygUpyTyRApQ5nJIRDMkpMlCUyeH5MKTMlChKFAshBIaFhQsKFJSUCCBoFDCcnMMyZSZmZIgWFJECwyUJQKQwoZkJQKZJSZ4WaGk0OFw4ZJQLIRAyhnM0IhpSUIk4UyZMwpCkkpmSWEQphQiBECIc4UkyQoZJOQoWFwiHKTOSUCwnKYUhTDJ4YWSUNCRDKGzQ5kkw5KARDMKGZklChlMKeSRCUMyTDMkwIkhQIkphQiB5ZKEiFDDmGFAyhEnXoEEGoUEAgQAuAP/4dggBAgcFTgZ9BJwCqACq/qj8rfq/+OXmLcykBllboDisroxCgz5KhCWsTFlFhMoVCi0LEwmUll0mI1IwgwsmJlRZYWULJJJFhaxMtctUxDCMjCMpaixYoosiwmAGGBQKZkiBEIIF5p5woYUMOBQCgZIZkw0IhyJaZBDzMMkyBQkkoAQQAggeFKEQrOgQEMQiBlDCgUOBEAIIBEAiEKGYUJYVMQv0lhkkoGEQChMChIRAMkIhKadKRNCJmUKGFDJChJQKBSUCgShTNKRAggQQoRJQzJDDCcApDCgRApPPQtSkQiUMlCgUMDIQyQyBSZT4RDeUsoUykIBBppuBGBxTu2uXv4Te8v7Du4+zgQC3iveBAfGCAfnwgQk=";
const MP3 = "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";
const MP3_MPEG2 = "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";
const MP3_INFO = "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";

function bytesOf(base64: string): number[] {
  const text = atob(base64);
  const out: number[] = [];
  for (let i = 0; i < text.length; i++) out.push(text.charCodeAt(i));
  return out;
}

// Matroska, written with every size eight bytes wide, which EBML allows and
// FFmpeg reads.
const EBML = 0x1A45DFA3;
const SEGMENT = 0x18538067;
const INFO = 0x1549A966;
const TIMECODE_SCALE = 0x2AD7B1;
const TRACKS = 0x1654AE6B;
const TRACK = 0xAE;
const NUMBER = 0xD7;
const TYPE = 0x83;
const CODEC = 0x86;
const PRIVATE = 0x63A2;
const DELAY = 0x56AA;
const AUDIO = 0xE1;
const RATE = 0xB5;
const OUTPUT_RATE = 0x78B5;
const CHANNELS = 0x9F;
const DEPTH = 0x6264;
const ENCODINGS = 0x6D80;
const ENCODING = 0x6240;
const SCOPE = 0x5032;
const COMPRESSION = 0x5034;
const ALGO = 0x4254;
const SETTINGS = 0x4255;
const CLUSTER = 0x1F43B675;
const TIMECODE = 0xE7;
const SIMPLE = 0xA3;
const GROUP = 0xA0;
const BLOCK = 0xA1;
const DISCARD = 0x75A2;
const CUES = 0x1C53BB6B;

function idBytes(id: number): number[] {
  const out: number[] = [];
  const width = id > 0xffffff ? 4 : id > 0xffff ? 3 : id > 0xff ? 2 : 1;
  for (let i = width - 1; i >= 0; i--) out.push(Math.floor(id / 2 ** (8 * i)) & 255);
  return out;
}

function el(id: number, ...parts: number[][]): number[] {
  const body: number[] = [];
  for (const part of parts) for (const b of part) body.push(b);
  const n = body.length;
  return [...idBytes(id), 0x01, 0, 0, 0, (n >>> 24) & 255, (n >>> 16) & 255, (n >>> 8) & 255, n & 255, ...body];
}

function uint(id: number, v: number): number[] {
  const bytes: number[] = [];
  do {
    bytes.unshift(v & 255);
    v = Math.floor(v / 256);
  } while (v > 0);
  return el(id, bytes);
}

function sint(id: number, v: number): number[] {
  const view = new DataView(new ArrayBuffer(4));
  view.setInt32(0, v);
  return el(id, [view.getUint8(0), view.getUint8(1), view.getUint8(2), view.getUint8(3)]);
}

function float(id: number, v: number): number[] {
  const view = new DataView(new ArrayBuffer(8));
  view.setFloat64(0, v);
  const bytes: number[] = [];
  for (let i = 0; i < 8; i++) bytes.push(view.getUint8(i));
  return el(id, bytes);
}

function text(id: number, s: string): number[] {
  const bytes: number[] = [];
  for (let i = 0; i < s.length; i++) bytes.push(s.charCodeAt(i));
  return el(id, bytes);
}

interface Track {
  number?: number;
  type?: number;
  codec: string;
  rate?: number;
  outputRate?: number;
  channels?: number;
  depth?: number;
  priv?: number[];
  delay?: number;
  encodings?: number[];
}

function track(t: Track): number[] {
  const audio: number[][] = [];
  if (t.rate !== undefined) audio.push(float(RATE, t.rate));
  if (t.outputRate !== undefined) audio.push(float(OUTPUT_RATE, t.outputRate));
  if (t.channels !== undefined) audio.push(uint(CHANNELS, t.channels));
  if (t.depth !== undefined) audio.push(uint(DEPTH, t.depth));
  const parts: number[][] = [uint(NUMBER, t.number ?? 1), uint(TYPE, t.type ?? 2), text(CODEC, t.codec), el(AUDIO, ...audio)];
  if (t.priv !== undefined) parts.push(el(PRIVATE, t.priv));
  if (t.delay !== undefined) parts.push(uint(DELAY, t.delay));
  if (t.encodings !== undefined) parts.push(el(ENCODINGS, t.encodings));
  return el(TRACK, ...parts);
}

// A block's header and its frames under the lacing named: none, Xiph's,
// fixed or EBML's.
function payload(frames: number[][], lacing: number, number: number): number[] {
  const out = [0x80 | number, 0, 0, lacing << 1];
  if (lacing !== 0) {
    out.push(frames.length - 1);
    if (lacing === 1) {
      for (let i = 0; i < frames.length - 1; i++) {
        let n = frames[i]!.length;
        while (n >= 255) {
          out.push(255);
          n -= 255;
        }
        out.push(n);
      }
    } else if (lacing === 3) {
      out.push(0x40 | (frames[0]!.length >> 8), frames[0]!.length & 255);
      for (let i = 1; i < frames.length - 1; i++) {
        const raw = frames[i]!.length - frames[i - 1]!.length + 8191;
        out.push(0x40 | (raw >> 8), raw & 255);
      }
    }
  }
  for (const frame of frames) for (const b of frame) out.push(b);
  return out;
}

function simple(frame: number[], number = 1): number[] {
  const block = payload([frame], 0, number);
  block[3] = 0x80;
  return el(SIMPLE, block);
}

function group(frames: number[][], discard: number | undefined, lacing = 0): number[] {
  const parts = [el(BLOCK, payload(frames, lacing, 1))];
  if (discard !== undefined) parts.push(sint(DISCARD, discard));
  return el(GROUP, ...parts);
}

function file(tracks: number[][], blocks: number[][], unknownCluster = false): ArrayBuffer {
  const header = el(EBML, uint(0x4286, 1), uint(0x42F7, 1), uint(0x42F2, 4), uint(0x42F3, 8), text(0x4282, "matroska"),
    uint(0x4287, 4), uint(0x4285, 2));
  const body: number[] = [];
  for (const block of blocks) for (const b of block) body.push(b);
  let cluster: number[];
  if (unknownCluster) {
    cluster = [...idBytes(CLUSTER), 0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, ...uint(TIMECODE, 0), ...body,
      ...el(CUES, [])];
  } else {
    cluster = el(CLUSTER, uint(TIMECODE, 0), body);
  }
  const bytes = [...header, ...el(SEGMENT, el(INFO, uint(TIMECODE_SCALE, 1000000)), el(TRACKS, ...tracks), cluster)];
  return new Uint8Array(bytes).buffer;
}

// A two-voice wave made with integers, so both sides start from the same
// samples, as bytes in the format named.
function wave(frames: number, channels: number, format: string): number[] {
  const out: number[] = [];
  const view = new DataView(new ArrayBuffer(4));
  for (let f = 0; f < frames; f++) {
    for (let c = 0; c < channels; c++) {
      const phase = (f * (37 + 11 * c)) % 400;
      const v = (phase < 200 ? phase - 100 : 300 - phase) * 200 + ((f * 13) % 7) * 50 - 150;
      if (format === "u8") out.push(((v >> 8) + 128) & 255);
      else if (format === "s16") out.push(v & 255, (v >> 8) & 255);
      else if (format === "s16be") out.push((v >> 8) & 255, v & 255);
      else if (format === "s24") out.push(0x5a, v & 255, (v >> 8) & 255);
      else if (format === "s24be") out.push((v >> 8) & 255, v & 255, 0xa5);
      else if (format === "s32") out.push(0x11, 0x22, v & 255, (v >> 8) & 255);
      else if (format === "f32") {
        view.setFloat32(0, v / 32768, true);
        out.push(view.getUint8(0), view.getUint8(1), view.getUint8(2), view.getUint8(3));
      } else out.push((f * 37 + c * 91) & 255);
    }
  }
  return out;
}

function packets(bytes: number[], size: number): number[][] {
  const out: number[][] = [];
  for (let i = 0; i < bytes.length; i += size) out.push(bytes.slice(i, i + size));
  return out;
}

function pcm(t: Track, format: string, frames: number, width: number, extra: (p: number[][]) => number[][] = (p) => p.map((f) => simple(f))): ArrayBuffer {
  const channels = t.channels ?? 1;
  return file([track(t)], extra(packets(wave(frames, channels, format), 200 * width * channels)));
}

function waveFormat(tag: number, channels: number, rate: number, bits: number, size: number): number[] {
  const view = new DataView(new ArrayBuffer(40));
  view.setUint16(0, tag, true);
  view.setUint16(2, channels, true);
  view.setUint32(4, rate, true);
  view.setUint32(8, (rate * channels * bits) / 8, true);
  view.setUint16(12, (channels * bits) / 8, true);
  view.setUint16(14, bits, true);
  if (size === 40) {
    view.setUint16(16, 22, true);
    view.setUint16(18, bits, true);
    view.setUint32(20, channels === 2 ? 3 : 4, true);
    const guid = [0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xaa, 0x00, 0x38, 0x9b, 0x71];
    for (let i = 0; i < 16; i++) view.setUint8(24 + i, guid[i]!);
  }
  const bytes: number[] = [];
  for (let i = 0; i < size; i++) bytes.push(view.getUint8(i));
  return bytes;
}

function encoding(algo: number, settings: number[] | undefined, scope = 1): number[] {
  const compression = [uint(ALGO, algo)];
  if (settings !== undefined) compression.push(el(SETTINGS, settings));
  return el(ENCODING, uint(SCOPE, scope), el(COMPRESSION, ...compression));
}

const LIT: Track = { codec: "A_PCM/INT/LIT", rate: 16000 };
const MS = 1000000;

const cases: [string, number, ArrayBuffer][] = [
  ["opus", 48000, new Uint8Array(bytesOf(OPUS)).buffer],
  ["vorbis", 22050, new Uint8Array(bytesOf(VORBIS)).buffer],
  ["flac", 22050, new Uint8Array(bytesOf(FLAC)).buffer],
  ["mp3", 44100, new Uint8Array(bytesOf(MP3)).buffer],
  ["mp3 mpeg-2", 22050, new Uint8Array(bytesOf(MP3_MPEG2)).buffer],
  ["mp3 info frame", 44100, new Uint8Array(bytesOf(MP3_INFO)).buffer],
  ["s16", 16000, pcm(LIT, "s16", 1000, 2)],
  ["u8", 16000, pcm({ ...LIT, depth: 8 }, "u8", 1000, 1)],
  ["s24 stereo", 16000, pcm({ ...LIT, depth: 24, channels: 2 }, "s24", 1000, 3)],
  ["s32", 16000, pcm({ ...LIT, depth: 32 }, "s32", 1000, 4)],
  ["s16be stereo", 16000, pcm({ codec: "A_PCM/INT/BIG", rate: 16000, channels: 2 }, "s16be", 1000, 2)],
  ["s24be", 16000, pcm({ codec: "A_PCM/INT/BIG", rate: 16000, depth: 24 }, "s24be", 1000, 3)],
  ["u8 big", 16000, pcm({ codec: "A_PCM/INT/BIG", rate: 16000, depth: 8 }, "u8", 1000, 1)],
  ["s32be", 16000, pcm({ codec: "A_PCM/INT/BIG", rate: 16000, depth: 32 }, "s32", 1000, 4)],
  ["f32", 16000, pcm({ codec: "A_PCM/FLOAT/IEEE", rate: 16000, depth: 32 }, "f32", 1000, 4)],
  ["f64", 16000, pcm({ codec: "A_PCM/FLOAT/IEEE", rate: 16000, depth: 64 }, "f32", 1000, 8)],
  ["default rate", 8000, pcm({ codec: "A_PCM/INT/LIT" }, "s16", 1000, 2)],
  ["output rate", 11025, pcm({ ...LIT, rate: 22050, outputRate: 11025 }, "s16", 1000, 2)],
  ["alaw", 8000, pcm({ codec: "A_MS/ACM", rate: 8000, priv: waveFormat(6, 1, 8000, 8, 18) }, "alaw", 1000, 1)],
  ["mulaw", 8000, pcm({ codec: "A_MS/ACM", rate: 8000, priv: waveFormat(7, 1, 8000, 8, 18) }, "mulaw", 1000, 1)],
  ["acm s16 stereo", 16000, pcm({ codec: "A_MS/ACM", rate: 16000, channels: 2, priv: waveFormat(1, 2, 16000, 16, 18) }, "s16", 1000, 2)],
  ["acm extensible", 16000, pcm({ codec: "A_MS/ACM", rate: 16000, channels: 2, priv: waveFormat(0xfffe, 2, 16000, 24, 40) }, "s24", 1000, 3)],
  ["acm fourteen", 16000, pcm({ codec: "A_MS/ACM", rate: 16000, priv: waveFormat(1, 1, 16000, 8, 14) }, "u8", 1000, 1)],
  ["unknown codec", 16000, pcm({ codec: "A_AC3", rate: 16000 }, "s16", 1000, 2)],
  ["header stripped", 16000, pcm({ ...LIT, encodings: encoding(3, [0x11, 0x22]) }, "s16", 1000, 2)],
  ["header stripped twice", 16000, pcm({ ...LIT, encodings: [...encoding(3, [0x11, 0x22]), ...encoding(3, [0x33])] }, "s16", 1000, 2)],
  ["zlib passed through", 16000, pcm({ ...LIT, encodings: encoding(0, undefined) }, "s16", 1000, 2)],
  ["delay", 16000, pcm({ ...LIT, delay: 5 * MS }, "s16", 1000, 2)],
  ["delay, end kept", 16000, pcm({ ...LIT, delay: 5 * MS }, "s16", 1000, 2, (p) => [...p.slice(0, -1).map((f) => simple(f)), group([p[p.length - 1]!], 3 * MS)])],
  ["delay, end taken", 16000, pcm({ ...LIT, delay: 5 * MS }, "s16", 1000, 2, (p) => [...p.slice(0, -1).map((f) => simple(f)), group([p[p.length - 1]!], 10 * MS)])],
  ["delay past a packet", 16000, pcm({ ...LIT, delay: 18750000 }, "s16", 1000, 2, (p) => [...p.slice(0, -1).map((f) => simple(f)), group([p[p.length - 1]!], 25 * MS)])],
  ["front", 16000, pcm(LIT, "s16", 1000, 2, (p) => [group([p[0]!], -2 * MS), ...p.slice(1).map((f) => simple(f))])],
  ["delay and front", 16000, pcm({ ...LIT, delay: 5 * MS }, "s16", 1000, 2, (p) => [group([p[0]!], -2 * MS), ...p.slice(1).map((f) => simple(f))])],
  ["padding mid-stream", 16000, pcm(LIT, "s16", 1000, 2, (p) => [simple(p[0]!), group([p[1]!], 3 * MS), ...p.slice(2).map((f) => simple(f))])],
  ["xiph laced", 16000, pcm(LIT, "s16", 1000, 2, (p) => [simple(p[0]!), group([p[1]!, p[2]!.slice(0, 150), p[3]!], 3 * MS, 1), simple(p[4]!)])],
  ["fixed laced", 16000, pcm(LIT, "s16", 1000, 2, (p) => [simple(p[0]!), group([p[1]!, p[2]!], 3 * MS, 2), simple(p[3]!), simple(p[4]!)])],
  ["ebml laced", 16000, pcm(LIT, "s16", 1000, 2, (p) => [group([p[0]!.slice(0, 100), p[1]!, p[2]!.slice(0, 300), p[3]!], undefined, 3), simple(p[4]!)])],
  ["odd packet", 16000, pcm(LIT, "s16", 1000, 2, (p) => [simple(p[0]!), simple(p[1]!.slice(0, 201)), simple(p[2]!)])],
  ["packet short of a frame", 16000, pcm(LIT, "s16", 1000, 2, (p) => [simple(p[0]!), simple(p[1]!.slice(0, 1)), simple(p[2]!)])],
  ["cluster of unknown size", 16000, file([track(LIT)], packets(wave(1000, 1, "s16"), 400).map((f) => simple(f)), true)],
  ["video first", 16000, file([track({ codec: "V_VP8", type: 1 }), track({ ...LIT, number: 2 })], packets(wave(1000, 1, "s16"), 400).map((f, i) => simple(f, 1 + (i % 2))))],
];

const at = [0, 1, 2, 99, 100, 199, 200, 201, 500, 777];
for (const [name, rate, bytes] of cases) {
  const ctx = new OfflineAudioContext({ numberOfChannels: 1, length: 1, sampleRate: rate });
  try {
    const buffer = await ctx.decodeAudioData(bytes);
    console.log(name, buffer.numberOfChannels, buffer.length, buffer.sampleRate);
    for (let c = 0; c < buffer.numberOfChannels; c++) {
      const data = buffer.getChannelData(c);
      let sum = 0;
      for (const v of data) sum += Math.abs(v);
      const points = [...at, data.length - 2, data.length - 1].filter((i) => i >= 0 && i < data.length);
      console.log(" ", c, sum.toFixed(4), points.map((i) => data[i]!.toFixed(7)).join(" "));
    }
  } catch (e) {
    console.log(name, "rejected", (e as DOMException).name, (e as Error).message);
  }
}
console.log("decode matroska: ok");
