// `AudioData`: samples in one of eight formats, and `copyTo` between them.
//
// Chrome's conversions, which a page's program sees the bits of: a copy that
// changes the sample type goes through a float bus, each integer format
// scaled by one factor below zero and another above, clipped at the ends,
// and every step in float rather than double.

import { type AllowSharedBufferSource, bytesOf, domException, transfer } from "./buffers.ts";

export type AudioSampleFormat =
  | "u8" | "s16" | "s32" | "f32"
  | "u8-planar" | "s16-planar" | "s32-planar" | "f32-planar";

export interface AudioDataInit {
  format: AudioSampleFormat;
  sampleRate: number;
  numberOfFrames: number;
  numberOfChannels: number;
  timestamp: number;
  data: AllowSharedBufferSource;
  transfer?: ArrayBuffer[];
}

export interface AudioDataCopyToOptions {
  planeIndex: number;
  frameOffset?: number;
  frameCount?: number;
  format?: AudioSampleFormat;
}

const MAX_CHANNELS = 32;
const MIN_RATE = 3000;
const MAX_RATE = 768000;

function width(format: AudioSampleFormat): number {
  if (format === "u8" || format === "u8-planar") return 1;
  if (format === "s16" || format === "s16-planar") return 2;
  return 4;
}

function planar(format: AudioSampleFormat): boolean {
  return format.endsWith("-planar");
}

// The sample type without its layout, which is what decides whether a copy
// converts.
function kind(format: AudioSampleFormat): number {
  if (format === "u8" || format === "u8-planar") return 0;
  if (format === "s16" || format === "s16-planar") return 1;
  if (format === "s32" || format === "s32-planar") return 2;
  return 3;
}

// `media::FixedSampleTypeTraits::ToFloat`, in float.
const INV_127 = Math.fround(1 / 127);
const INV_128 = Math.fround(1 / 128);
const INV_32767 = Math.fround(1 / 32767);
const INV_32768 = Math.fround(1 / 32768);
const INV_2_31 = Math.fround(1 / 2147483648);

function toFloat(k: number, v: number): number {
  if (k === 0) {
    const off = v - 128;
    return Math.fround(off * (off < 0 ? INV_128 : INV_127));
  }
  if (k === 1) return Math.fround(v * (v < 0 ? INV_32768 : INV_32767));
  if (k === 2) return Math.fround(Math.fround(v) * INV_2_31);
  return v;
}

// `FromFloat`, with the clip at both ends and the truncation a cast makes.
// A NaN reaches the cast, which on x86 converts to 32 bits and answers the
// integer indefinite value, whose low eight and sixteen bits are zero.
function fromFloat(k: number, x: number): number {
  if (k === 3) return Number.isNaN(x) ? 0 : x < -1 ? -1 : x > 1 ? 1 : x;
  if (Number.isNaN(x)) return k === 2 ? -2147483648 : 0;
  if (k === 0) {
    if (x < 0) return x <= -1 ? 0 : Math.trunc(Math.fround(Math.fround(x * 128) + 128));
    return x >= 1 ? 255 : Math.trunc(Math.fround(Math.fround(x * 127) + 128));
  }
  if (k === 1) {
    if (x < 0) return x <= -1 ? -32768 : Math.trunc(Math.fround(x * 32768));
    return x >= 1 ? 32767 : Math.trunc(Math.fround(x * 32767));
  }
  if (x < 0) return x <= -1 ? -2147483648 : Math.trunc(Math.fround(x * 2147483648));
  return x >= 1 ? 2147483647 : Math.trunc(Math.fround(x * 2147483648));
}

function read(k: number, view: DataView, at: number): number {
  if (k === 0) return view.getUint8(at);
  if (k === 1) return view.getInt16(at * 2, true);
  if (k === 2) return view.getInt32(at * 4, true);
  return view.getFloat32(at * 4, true);
}

function write(k: number, view: DataView, at: number, v: number): void {
  if (k === 0) view.setUint8(at, v);
  else if (k === 1) view.setInt16(at * 2, v, true);
  else if (k === 2) view.setInt32(at * 4, v, true);
  else view.setFloat32(at * 4, v, true);
}

// Web IDL's `[EnforceRange] unsigned long`.
function enforce(value: number, what: string, prefix: string, max: number): number {
  if (!Number.isFinite(value)) {
    throw new TypeError(`${prefix}Failed to read the '${what}' property from 'AudioDataInit': Value is not a finite number.`);
  }
  const n = Math.trunc(value);
  if (n < 0 || n > max) {
    throw new TypeError(`${prefix}Failed to read the '${what}' property from 'AudioDataInit': Value is outside the '${max === 4294967295 ? "unsigned long" : "long long"}' value range.`);
  }
  return n;
}

const CONSTRUCT = "Failed to construct 'AudioData': ";

export class AudioData {
  _format: AudioSampleFormat | null;
  readonly _rate: number;
  readonly _frames: number;
  readonly _channels: number;
  readonly _timestamp: number;
  _bytes: Uint8Array | null;
  // The samples as floats, a channel each, made the first time a copy
  // converts and kept for the next.
  _bus: Float32Array[] | null = null;

  constructor(init: AudioDataInit) {
    const channels = enforce(init.numberOfChannels, "numberOfChannels", CONSTRUCT, 4294967295);
    const frames = enforce(init.numberOfFrames, "numberOfFrames", CONSTRUCT, 4294967295);
    const timestamp = Math.trunc(init.timestamp);
    if (!Number.isFinite(init.sampleRate)) {
      throw new TypeError(`${CONSTRUCT}Failed to read the 'sampleRate' property from 'AudioDataInit': The provided float value is non-finite.`);
    }
    const format = init.format;
    this._timestamp = timestamp;
    this._format = null;
    this._rate = 0;
    this._frames = 0;
    this._channels = 0;
    this._bytes = null;
    if (channels === 0) throw new TypeError(`${CONSTRUCT}numberOfChannels must be greater than 0.`);
    if (channels > MAX_CHANNELS) {
      throw domException("NotSupportedError",
        `${CONSTRUCT}numberOfChannels exceeds supported implementation limits: ${channels} vs ${MAX_CHANNELS}.`);
    }
    if (frames === 0) throw new TypeError(`${CONSTRUCT}numberOfFrames must be greater than 0.`);
    const total = width(format) * channels * frames;
    if (total > 4294967295) throw new TypeError(`${CONSTRUCT}AudioData allocation size exceeds implementation limits.`);
    const source = bytesOf(init.data);
    if (source === null) throw new TypeError(`${CONSTRUCT}data is detached.`);
    if (total > source.byteLength) {
      throw new TypeError(`${CONSTRUCT}data is too small: needs ${total} bytes, received ${source.byteLength}.`);
    }
    const bytes = source.slice(0, total);
    transfer(init.transfer, CONSTRUCT);
    const rate = Math.trunc(Math.fround(init.sampleRate));
    if (rate < MIN_RATE || rate > MAX_RATE) {
      throw domException("NotSupportedError",
        `${CONSTRUCT}sampleRate is outside of supported implementation limits: need between ${MIN_RATE} and ${MAX_RATE}, received ${rate}.`);
    }
    this._format = format;
    this._rate = rate;
    this._frames = frames;
    this._channels = channels;
    this._bytes = bytes;
  }

  get format(): AudioSampleFormat | null { return this._format; }
  get sampleRate(): number { return this._bytes === null ? 0 : this._rate; }
  get numberOfFrames(): number { return this._bytes === null ? 0 : this._frames; }
  get numberOfChannels(): number { return this._bytes === null ? 0 : this._channels; }
  get timestamp(): number { return this._timestamp; }
  get duration(): number {
    if (this._bytes === null) return 0;
    return Math.trunc(this._frames * 1000000 / this._rate);
  }

  allocationSize(options: AudioDataCopyToOptions): number {
    return this._size(options, "allocationSize");
  }

  _size(options: AudioDataCopyToOptions, method: string): number {
    const prefix = `Failed to execute '${method}' on 'AudioData': `;
    const own = this._format;
    if (this._bytes === null || own === null) {
      throw domException("InvalidStateError",
        method === "copyTo" ? `${prefix}Cannot copy closed AudioData.` : `${prefix}AudioData is closed.`);
    }
    const format = options.format ?? own;
    const last = planar(format) ? this._channels - 1 : 0;
    if (options.planeIndex > last) throw new RangeError(`${prefix}Invalid planeIndex.`);
    const offset = options.frameOffset ?? 0;
    if (offset >= this._frames) {
      throw new RangeError(`${prefix}Frame offset exceeds total frames (${offset} >= ${this._frames}).`);
    }
    const available = this._frames - offset;
    const count = options.frameCount ?? available;
    if (count > available) {
      throw new RangeError(`${prefix}Frame count exceeds available_frames frames (${count} > ${available}).`);
    }
    const samples = planar(format) ? count : count * this._channels;
    return samples * width(format);
  }

  copyTo(destination: AllowSharedBufferSource, options: AudioDataCopyToOptions): void {
    const size = this._size(options, "copyTo");
    const prefix = "Failed to execute 'copyTo' on 'AudioData': ";
    const dest = bytesOf(destination);
    if (dest === null) throw new RangeError(`${prefix}destination is detached.`);
    if (dest.byteLength < size) throw new RangeError(`${prefix}destination is not large enough.`);
    const src = this._format!;
    const bytes = this._bytes!;
    const format = options.format ?? src;
    const offset = options.frameOffset ?? 0;
    const count = options.frameCount ?? this._frames - offset;
    const channels = this._channels;
    const out = new DataView(dest.buffer, dest.byteOffset, dest.byteLength);
    const to = kind(format);
    if (kind(src) !== to) {
      const bus = this._floats();
      if (planar(format)) {
        const channel = bus[options.planeIndex]!;
        for (let i = 0; i < count; i++) write(to, out, i, fromFloat(to, channel[offset + i]!));
      } else {
        for (let i = 0; i < count; i++) {
          for (let c = 0; c < channels; c++) write(to, out, i * channels + c, fromFloat(to, bus[c]![offset + i]!));
        }
      }
      return;
    }
    const k = kind(src);
    const from = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    if (!planar(src) && planar(format)) {
      for (let i = 0; i < count; i++) write(k, out, i, read(k, from, (offset + i) * channels + options.planeIndex));
      return;
    }
    if (planar(src) && !planar(format)) {
      for (let c = 0; c < channels; c++) {
        const base = c * this._frames + offset;
        for (let i = 0; i < count; i++) write(k, out, i * channels + c, read(k, from, base + i));
      }
      return;
    }
    const w = width(src);
    const start = planar(src) ? (options.planeIndex * this._frames + offset) * w : offset * channels * w;
    dest.set(bytes.subarray(start, start + size));
  }

  // `AudioBuffer::ReadFrames`: every sample to float, a channel at a time.
  _floats(): Float32Array[] {
    if (this._bus !== null) return this._bus;
    const src = this._format!;
    const bytes = this._bytes!;
    const from = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const k = kind(src);
    const frames = this._frames;
    const channels = this._channels;
    const bus: Float32Array[] = [];
    for (let c = 0; c < channels; c++) {
      const channel = new Float32Array(frames);
      for (let i = 0; i < frames; i++) {
        const at = planar(src) ? c * frames + i : i * channels + c;
        channel[i] = toFloat(k, read(k, from, at));
      }
      bus.push(channel);
    }
    this._bus = bus;
    return bus;
  }

  clone(): AudioData {
    const bytes = this._bytes;
    const format = this._format;
    if (bytes === null || format === null) {
      throw domException("InvalidStateError", "Failed to execute 'clone' on 'AudioData': Cannot clone closed AudioData.");
    }
    return new AudioData({
      format, sampleRate: this._rate, numberOfFrames: this._frames, numberOfChannels: this._channels,
      timestamp: this._timestamp, data: bytes,
    });
  }

  close(): void {
    this._bytes = null;
    this._bus = null;
    this._format = null;
  }
}
