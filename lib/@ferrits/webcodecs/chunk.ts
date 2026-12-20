// `EncodedAudioChunk` and `EncodedVideoChunk`: bytes a codec made or will
// read, with the time they cover. The bytes are copied in, or taken where the
// program transfers the buffer that holds them.

import { type AllowSharedBufferSource, bytesOf, transfer } from "./buffers.ts";

export type EncodedAudioChunkType = "key" | "delta";
export type EncodedVideoChunkType = "key" | "delta";

export interface EncodedAudioChunkInit {
  type: EncodedAudioChunkType;
  timestamp: number;
  duration?: number;
  data: AllowSharedBufferSource;
  transfer?: ArrayBuffer[];
}

export interface EncodedVideoChunkInit {
  type: EncodedVideoChunkType;
  timestamp: number;
  duration?: number;
  data: AllowSharedBufferSource;
  transfer?: ArrayBuffer[];
}

// The largest a `TimeDelta` holds, which a duration is clamped to.
const FINITE_MAX = 9223372036854775807;

function made(init: EncodedAudioChunkInit | EncodedVideoChunkInit, what: string): Uint8Array {
  const prefix = `Failed to construct '${what}': `;
  const source = bytesOf(init.data);
  const bytes = source === null ? new Uint8Array(0) : source.slice();
  transfer(init.transfer, prefix);
  return bytes;
}

function copyInto(bytes: Uint8Array, destination: AllowSharedBufferSource, what: string): void {
  const dest = bytesOf(destination);
  if (dest === null || dest.byteLength < bytes.byteLength) {
    throw new TypeError(`Failed to execute 'copyTo' on '${what}': destination is not large enough.`);
  }
  dest.set(bytes);
}

export class EncodedAudioChunk {
  readonly _type: EncodedAudioChunkType;
  readonly _timestamp: number;
  readonly _duration: number | null;
  readonly _bytes: Uint8Array;

  constructor(init: EncodedAudioChunkInit) {
    this._bytes = made(init, "EncodedAudioChunk");
    this._type = init.type;
    this._timestamp = Math.trunc(init.timestamp);
    const duration = init.duration;
    this._duration = duration === undefined ? null : Math.min(Math.trunc(duration), FINITE_MAX);
  }

  get type(): EncodedAudioChunkType { return this._type; }
  get timestamp(): number { return this._timestamp; }
  get duration(): number | null { return this._duration; }
  get byteLength(): number { return this._bytes.byteLength; }

  copyTo(destination: AllowSharedBufferSource): void {
    copyInto(this._bytes, destination, "EncodedAudioChunk");
  }
}

export class EncodedVideoChunk {
  readonly _type: EncodedVideoChunkType;
  readonly _timestamp: number;
  readonly _duration: number | null;
  readonly _bytes: Uint8Array;

  constructor(init: EncodedVideoChunkInit) {
    this._bytes = made(init, "EncodedVideoChunk");
    this._type = init.type;
    this._timestamp = Math.trunc(init.timestamp);
    const duration = init.duration;
    this._duration = duration === undefined ? null : Math.min(Math.trunc(duration), FINITE_MAX);
  }

  get type(): EncodedVideoChunkType { return this._type; }
  get timestamp(): number { return this._timestamp; }
  get duration(): number | null { return this._duration; }
  get byteLength(): number { return this._bytes.byteLength; }

  copyTo(destination: AllowSharedBufferSource): void {
    copyInto(this._bytes, destination, "EncodedVideoChunk");
  }
}
