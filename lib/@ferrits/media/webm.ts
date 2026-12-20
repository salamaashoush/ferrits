// Minimal spec-compliant streaming WebM / EBML muxer in pure TypeScript.
// Supports VP8 (V_VP8), VP9 (V_VP9), AV1 (V_AV1), and Opus (A_OPUS with
// RFC 7845 OpusHead CodecPrivate), emitting live EBML Clusters for MediaRecorder.

export interface WebmVideoTrack {
  codecId: "V_VP8" | "V_VP9" | "V_AV1";
  width: number;
  height: number;
}

export interface WebmAudioTrack {
  codecId: "A_OPUS";
  sampleRate: number;
  channels: number;
  codecPrivate?: Uint8Array;
}

function encodeVintSize(value: number): Uint8Array {
  if (value < 0x7f) return new Uint8Array([0x80 | value]);
  if (value < 0x3fff) return new Uint8Array([0x40 | (value >>> 8), value & 0xff]);
  if (value < 0x1fffff) {
    return new Uint8Array([0x20 | (value >>> 16), (value >>> 8) & 0xff, value & 0xff]);
  }
  return new Uint8Array([
    0x10 | ((value >>> 24) & 0x0f),
    (value >>> 16) & 0xff,
    (value >>> 8) & 0xff,
    value & 0xff,
  ]);
}

function encodeId(id: number): Uint8Array {
  if (id <= 0xff) return new Uint8Array([id]);
  if (id <= 0xffff) return new Uint8Array([(id >>> 8) & 0xff, id & 0xff]);
  if (id <= 0xffffff) return new Uint8Array([(id >>> 16) & 0xff, (id >>> 8) & 0xff, id & 0xff]);
  return new Uint8Array([
    (id >>> 24) & 0xff,
    (id >>> 16) & 0xff,
    (id >>> 8) & 0xff,
    id & 0xff,
  ]);
}

function concatBytes(parts: Uint8Array[]): Uint8Array {
  let total = 0;
  for (let i = 0; i < parts.length; i++) total += parts[i]!.byteLength;
  const out = new Uint8Array(total);
  let off = 0;
  for (let i = 0; i < parts.length; i++) {
    out.set(parts[i]!, off);
    off += parts[i]!.byteLength;
  }
  return out;
}

function element(id: number, payload: Uint8Array): Uint8Array {
  return concatBytes([encodeId(id), encodeVintSize(payload.byteLength), payload]);
}

function unknownSizeElement(id: number): Uint8Array {
  // 8-byte EBML unknown size (0x01ffffffffffffff) for streaming Segment/Cluster
  return concatBytes([
    encodeId(id),
    new Uint8Array([0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
  ]);
}

function uintElement(id: number, value: number): Uint8Array {
  const bytes: number[] = [];
  let v = Math.max(0, Math.floor(value));
  if (v === 0) {
    bytes.push(0);
  } else {
    while (v > 0) {
      bytes.unshift(v & 0xff);
      v = Math.floor(v / 256);
    }
  }
  return element(id, new Uint8Array(bytes));
}

function float64Element(id: number, value: number): Uint8Array {
  const buf = new ArrayBuffer(8);
  new DataView(buf).setFloat64(0, value, false);
  return element(id, new Uint8Array(buf));
}

function asciiElement(id: number, text: string): Uint8Array {
  const bytes = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i++) bytes[i] = text.charCodeAt(i) & 0x7f;
  return element(id, bytes);
}

function makeOpusHead(channels: number, sampleRate: number): Uint8Array {
  // RFC 7845 Section 5.1: 19-byte OpusHead
  const out = new Uint8Array(19);
  const magic = "OpusHead";
  for (let i = 0; i < 8; i++) out[i] = magic.charCodeAt(i);
  const dv = new DataView(out.buffer);
  out[8] = 1; // version
  out[9] = Math.max(1, Math.min(255, channels));
  dv.setUint16(10, 312, true); // pre-skip (typical 6.5ms at 48kHz)
  dv.setUint32(12, Math.floor(sampleRate), true);
  dv.setInt16(16, 0, true); // output gain
  out[18] = 0; // channel mapping family 0
  return out;
}

export class WebmMuxer {
  private readonly video: WebmVideoTrack | null;
  private readonly audio: WebmAudioTrack | null;
  private headerEmitted = false;
  private clusterOpen = false;
  private clusterStartMs = 0;
  private pending: Uint8Array[] = [];

  constructor(video: WebmVideoTrack | null, audio: WebmAudioTrack | null) {
    this.video = video;
    this.audio = audio;
  }

  private emitHeader(): void {
    if (this.headerEmitted) return;
    this.headerEmitted = true;

    const ebmlHeader = element(0x1a45dfa3, concatBytes([
      uintElement(0x4286, 1), // EBMLVersion
      uintElement(0x42f7, 1), // EBMLReadVersion
      uintElement(0x42f2, 4), // EBMLMaxIDLength
      uintElement(0x42f3, 8), // EBMLMaxSizeLength
      asciiElement(0x4282, "webm"), // DocType
      uintElement(0x4287, 4), // DocTypeVersion
      uintElement(0x4285, 2), // DocTypeReadVersion
    ]));

    const info = element(0x1549a966, concatBytes([
      uintElement(0x2ad7b1, 1_000_000), // TimecodeScale: 1ms per tick
      asciiElement(0x4d80, "ferrits"), // MuxingApp
      asciiElement(0x5741, "ferrits"), // WritingApp
    ]));

    const trackEntries: Uint8Array[] = [];
    if (this.video !== null) {
      const videoInfo = element(0xe0, concatBytes([
        uintElement(0xb0, this.video.width),
        uintElement(0xba, this.video.height),
      ]));
      trackEntries.push(element(0xae, concatBytes([
        uintElement(0xd7, 1), // TrackNumber = 1
        uintElement(0x73c5, 1), // TrackUID
        uintElement(0x83, 1), // TrackType = video
        asciiElement(0x86, this.video.codecId),
        videoInfo,
      ])));
    }
    if (this.audio !== null) {
      const trackNum = this.video !== null ? 2 : 1;
      const audioInfo = element(0xe1, concatBytes([
        float64Element(0xb5, this.audio.sampleRate),
        uintElement(0x9f, this.audio.channels),
      ]));
      const codecPrivate = this.audio.codecPrivate !== undefined && this.audio.codecPrivate.byteLength > 0
        ? this.audio.codecPrivate
        : makeOpusHead(this.audio.channels, this.audio.sampleRate);
      trackEntries.push(element(0xae, concatBytes([
        uintElement(0xd7, trackNum),
        uintElement(0x73c5, trackNum),
        uintElement(0x83, 2), // TrackType = audio
        asciiElement(0x86, this.audio.codecId),
        element(0x63a2, codecPrivate),
        audioInfo,
      ])));
    }

    const tracks = element(0x1654ae6b, concatBytes(trackEntries));
    this.pending.push(ebmlHeader, unknownSizeElement(0x18538067), info, tracks);
  }

  private ensureCluster(timeMs: number, isKeyFrame: boolean): number {
    const rel = timeMs - this.clusterStartMs;
    if (!this.clusterOpen || rel < 0 || rel > 30000 || (isKeyFrame && rel >= 5000)) {
      this.clusterOpen = true;
      this.clusterStartMs = timeMs;
      this.pending.push(unknownSizeElement(0x1f43b675), uintElement(0xe7, timeMs));
      return 0;
    }
    return rel;
  }

  addVideoChunk(data: Uint8Array, timestampUs: number, keyFrame: boolean): void {
    if (this.video === null) return;
    this.emitHeader();
    const timeMs = Math.max(0, Math.round(timestampUs / 1000));
    const rel = this.ensureCluster(timeMs, keyFrame);
    this.emitSimpleBlock(1, rel, keyFrame, data);
  }

  addAudioChunk(data: Uint8Array, timestampUs: number, keyFrame: boolean): void {
    if (this.audio === null) return;
    this.emitHeader();
    const trackNum = this.video !== null ? 2 : 1;
    const timeMs = Math.max(0, Math.round(timestampUs / 1000));
    const rel = this.ensureCluster(timeMs, this.video === null && keyFrame);
    this.emitSimpleBlock(trackNum, rel, keyFrame, data);
  }

  private emitSimpleBlock(trackNum: number, relMs: number, keyFrame: boolean, payload: Uint8Array): void {
    const header = new Uint8Array(4);
    header[0] = 0x80 | (trackNum & 0x7f);
    const clamped = Math.max(-32768, Math.min(32767, Math.round(relMs)));
    header[1] = (clamped >>> 8) & 0xff;
    header[2] = clamped & 0xff;
    header[3] = keyFrame ? 0x80 : 0x00;
    this.pending.push(element(0xa3, concatBytes([header, payload])));
  }

  drain(): Uint8Array | null {
    if (this.pending.length === 0) return null;
    const chunk = concatBytes(this.pending);
    this.pending = [];
    return chunk;
  }
}
