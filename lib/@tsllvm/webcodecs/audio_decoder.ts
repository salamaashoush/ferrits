// `AudioDecoder`: encoded chunks in, `AudioData` out, over the codecs
// `runtime/codec_audio.c` holds.
//
// The control queue is Chrome's `DecoderTemplate`: a method validates and
// throws where the program called it, and what it asks for is a request
// worked through in a task of its own, so an output, an error and a settled
// flush reach the program after the call that caused them returns.

import * as raw from "tsllvm:webcodecs/raw";

import { AudioData, type AudioSampleFormat } from "./audio_data.ts";
import { type AllowSharedBufferSource, bytesOf, domException } from "./buffers.ts";
import { EncodedAudioChunk } from "./chunk.ts";
import {
  type CodecState,
  type WebCodecsErrorCallback,
  abortError,
  closedError,
  prefix,
  report,
  unconfiguredError,
} from "./codec.ts";

export interface AudioDecoderConfig {
  codec: string;
  sampleRate: number;
  numberOfChannels: number;
  description?: AllowSharedBufferSource;
}

export interface AudioDecoderSupport {
  supported: boolean;
  config: AudioDecoderConfig;
}

export interface AudioDecoderInit {
  output: (output: AudioData) => void;
  error: WebCodecsErrorCallback;
}

const OWNER = "AudioDecoder";

// The codecs `runtime/codec_audio.c` numbers, by the strings the codec
// registry and Chrome's parser accept for each.
const OPUS = 1;
const AAC = 2;
const MP3 = 3;
const FLAC = 4;
const VORBIS = 5;
const PCM_U8 = 6;
const PCM_S16 = 7;
const PCM_S24 = 8;
const PCM_S32 = 9;
const PCM_F32 = 10;
const ULAW = 11;
const ALAW = 12;
// A string Chrome parses and has no decoder for.
const UNKNOWN = 0;

const FORMATS: AudioSampleFormat[] = ["u8", "s16", "s32", "f32", "u8-planar", "s16-planar", "s32-planar", "f32-planar"];

// `TryGetPcmCodec`, which compares without case, then
// `ParseAudioCodecString`, which does not.
function codecOf(codec: string): number {
  const lower = codec.toLowerCase();
  if (lower === "ulaw") return ULAW;
  if (lower === "alaw") return ALAW;
  if (lower === "pcm-u8") return PCM_U8;
  if (lower === "pcm-s16") return PCM_S16;
  if (lower === "pcm-s24") return PCM_S24;
  if (lower === "pcm-s32") return PCM_S32;
  if (lower === "pcm-f32") return PCM_F32;
  if (codec === "opus") return OPUS;
  if (codec === "flac") return FLAC;
  if (codec === "vorbis") return VORBIS;
  if (codec === "mp3" || codec === "mp4a.69" || codec === "mp4a.6B" || codec === "mp4a.6b") return MP3;
  if (codec === "mp4a.40.2" || codec === "mp4a.40.02" || codec === "mp4a.40.5" || codec === "mp4a.40.05" ||
      codec === "mp4a.40.29" || codec === "mp4a.66" || codec === "mp4a.67" || codec === "mp4a.68") return AAC;
  return UNKNOWN;
}

// `IsValidAudioDecoderConfig`: what `configure` and `isConfigSupported`
// throw a `TypeError` for, or null.
function invalid(config: AudioDecoderConfig): string | null {
  if (config.numberOfChannels === 0) {
    return `Invalid channel count; channel count must be non-zero, received ${config.numberOfChannels}.`;
  }
  if (config.sampleRate === 0) return `Invalid sample rate; sample rate must be non-zero, received ${config.sampleRate}.`;
  if (config.codec.trim().length === 0) return "Invalid codec; codec is required.";
  const codec = codecOf(config.codec);
  if (codec >= PCM_U8) return null;
  if ((config.codec === "flac" || config.codec === "vorbis") && config.description === undefined) {
    return "Invalid config; description is required.";
  }
  if (config.codec === "opus" && config.numberOfChannels > 2 && config.description === undefined) {
    return "Invalid config; description is required for multi-channel Opus.";
  }
  if (config.description !== undefined && bytesOf(config.description) === null) {
    return "Invalid config; description is detached.";
  }
  return null;
}

function copyConfig(config: AudioDecoderConfig): AudioDecoderConfig {
  const copy: AudioDecoderConfig = {
    codec: config.codec,
    sampleRate: config.sampleRate,
    numberOfChannels: config.numberOfChannels,
  };
  const description = config.description;
  if (description !== undefined) {
    const bytes = bytesOf(description);
    if (bytes !== null && bytes.byteLength > 0) copy.description = bytes.slice().buffer;
  }
  return copy;
}

const CONFIGURE = 0;
const DECODE = 1;
const FLUSH = 2;
const RESET = 3;

interface Request {
  type: number;
  generation: number;
  codec: number;
  config: AudioDecoderConfig | null;
  // Why `configure` will fail once it is worked, which Chrome decides at
  // the call and reports from the queue.
  refusal: string | null;
  chunk: EncodedAudioChunk | null;
  resolve: (() => void) | null;
  reject: ((error: DOMException) => void) | null;
}

function request(type: number, generation: number): Request {
  return { type, generation, codec: UNKNOWN, config: null, refusal: null, chunk: null, resolve: null, reject: null };
}

export class AudioDecoder extends EventTarget {
  _state: CodecState = "unconfigured";
  _output: ((output: AudioData) => void) | null;
  _error: WebCodecsErrorCallback | null;
  _requests: Request[] = [];
  _pending = 0;
  _generation = 0;
  _requireKey = true;
  _codec: MediaValue | null = null;
  _working = false;
  _dequeueOwed = false;
  _closing = false;
  _failure: DOMException | null = null;
  _ondequeue: ((event: Event) => void) | null = null;
  _ondequeueListening = false;

  constructor(init: AudioDecoderInit) {
    super();
    this._output = init.output;
    this._error = init.error;
  }

  get state(): CodecState { return this._state; }
  get decodeQueueSize(): number { return this._pending; }

  get ondequeue(): ((event: Event) => void) | null { return this._ondequeue; }
  set ondequeue(handler: ((event: Event) => void) | null) {
    this._ondequeue = handler;
    if (handler !== null && !this._ondequeueListening) {
      this._ondequeueListening = true;
      this.addEventListener("dequeue", (event: Event) => {
        const current = this._ondequeue;
        if (current !== null) current(event);
      });
    }
  }

  configure(config: AudioDecoderConfig): void {
    if (this._state === "closed") throw closedError("configure", "decode", OWNER);
    const why = invalid(config);
    if (why !== null) throw new TypeError(prefix("configure", OWNER) + why);
    const r = request(CONFIGURE, this._generation);
    r.codec = codecOf(config.codec);
    r.config = copyConfig(config);
    if (r.codec === UNKNOWN) {
      r.refusal = "Unknown or ambiguous codec name.";
    } else if (config.codec === "opus" && config.description !== undefined &&
        (bytesOf(config.description)?.byteLength ?? 0) < 19) {
      r.refusal = "Invalid config; description is too short.";
    }
    this._state = "configured";
    this._requireKey = true;
    this._push(r);
  }

  decode(chunk: EncodedAudioChunk): void {
    if (this._state === "closed") throw closedError("decode", "decode", OWNER);
    if (this._state === "unconfigured") throw unconfiguredError("decode", OWNER);
    if (this._requireKey && chunk.type !== "key") {
      throw domException("DataError", `Failed to execute 'decode' on '${OWNER}'`);
    }
    this._requireKey = false;
    const r = request(DECODE, this._generation);
    r.chunk = chunk;
    this._pending++;
    this._push(r);
  }

  flush(): Promise<void> {
    if (this._state === "closed") return Promise.reject(closedError("flush", "flush", OWNER));
    if (this._state === "unconfigured") return Promise.reject(unconfiguredError("flush", OWNER));
    this._requireKey = true;
    const r = request(FLUSH, this._generation);
    const done = new Promise<void>((resolve, reject) => {
      r.resolve = resolve;
      r.reject = reject;
    });
    this._push(r);
    return done;
  }

  reset(): void {
    if (this._state === "closed") throw closedError("reset", "reset", OWNER);
    this._resetAlgorithm();
  }

  close(): void {
    if (this._state === "closed") throw closedError("close", "close", OWNER);
    this._shutdown(null);
  }

  static isConfigSupported(config: AudioDecoderConfig): Promise<AudioDecoderSupport> {
    const why = invalid(config);
    if (why !== null) throw new TypeError(prefix("isConfigSupported", OWNER) + why);
    const codec = codecOf(config.codec);
    return Promise.resolve({ supported: codec !== UNKNOWN, config: copyConfig(config) });
  }

  _push(r: Request): void {
    this._requests.push(r);
    if (!this._working) {
      this._working = true;
      setImmediate(() => this._work());
    }
  }

  // Every request a task has, in order. One whose generation a reset or a
  // close has passed is dropped, and a flush among them is told why.
  _work(): void {
    this._working = false;
    while (this._requests.length > 0 && this._state !== "closed") {
      const r = this._requests.shift()!;
      if (r.generation !== this._generation) {
        if (r.reject !== null) r.reject(this._failure ?? abortError(this._closing));
        continue;
      }
      if (r.type === CONFIGURE) {
        if (!this._configure(r)) return;
      } else if (r.type === DECODE) {
        this._pending--;
        this._scheduleDequeue();
        if (!this._decode(r.chunk!)) return;
      } else if (r.type === FLUSH) {
        if (r.resolve !== null) r.resolve();
      } else if (r.type === RESET) {
        const codec = this._codec;
        if (codec !== null) raw.audioReset(codec);
      }
    }
  }

  _configure(r: Request): boolean {
    if (r.refusal !== null) {
      this._shutdown(domException("NotSupportedError", r.refusal));
      return false;
    }
    const config = r.config!;
    const description = config.description === undefined ? null : bytesOf(config.description);
    const codec = raw.audioDecoder(r.codec, config.sampleRate, config.numberOfChannels,
      description ?? new Uint8Array(0));
    if (codec === null) {
      this._shutdown(domException("NotSupportedError",
        "Unsupported configuration. Check isConfigSupported() prior to calling configure()."));
      return false;
    }
    this._codec = codec;
    return true;
  }

  _decode(chunk: EncodedAudioChunk): boolean {
    const codec = this._codec;
    if (codec === null) return true;
    if (chunk.byteLength === 0) {
      this._shutdown(domException("EncodingError", "Null or empty decoder buffer."));
      return false;
    }
    if (raw.audioDecode(codec, chunk._bytes, chunk.timestamp) === 0) {
      this._shutdown(domException("EncodingError", "Decoding error."));
      return false;
    }
    const meta = new Float64Array(5);
    const generation = this._generation;
    for (;;) {
      const size = raw.audioNext(codec, meta);
      if (size === 0) break;
      const bytes = new Uint8Array(size);
      raw.audioTake(codec, bytes);
      if (generation !== this._generation || this._state !== "configured") continue;
      const output = new AudioData({
        format: FORMATS[meta[0] ?? 3] ?? "f32",
        sampleRate: meta[1] ?? 48000,
        numberOfFrames: meta[2] ?? 0,
        numberOfChannels: meta[3] ?? 1,
        timestamp: meta[4] ?? 0,
        data: bytes,
        transfer: [bytes.buffer],
      });
      const callback = this._output;
      if (callback !== null) {
        try {
          callback(output);
        } catch (e) {
          report(e);
        }
      }
    }
    return true;
  }

  _scheduleDequeue(): void {
    if (this._dequeueOwed) return;
    this._dequeueOwed = true;
    setImmediate(() => {
      this._dequeueOwed = false;
      this.dispatchEvent(new Event("dequeue"));
    });
  }

  _resetAlgorithm(): void {
    if (this._state === "unconfigured") return;
    this._state = "unconfigured";
    this._generation++;
    this._pending = 0;
    this._scheduleDequeue();
    const passed = this._requests;
    this._requests = [];
    for (const r of passed) if (r.reject !== null) r.reject(this._failure ?? abortError(this._closing));
    this._push(request(RESET, this._generation));
  }

  // Chrome's `Shutdown`: what is waiting is rejected with the error, or as
  // aborted by a close, the codec goes, and the error callback is told last.
  _shutdown(error: DOMException | null): void {
    if (this._state === "closed") return;
    this._closing = true;
    this._failure = error;
    this._resetAlgorithm();
    this._requests = [];
    this._state = "closed";
    const callback = this._error;
    this._output = null;
    this._error = null;
    this._codec = null;
    this._pending = 0;
    this._scheduleDequeue();
    if (error !== null && callback !== null) {
      try {
        callback(error);
      } catch (e) {
        report(e);
      }
    }
  }
}
