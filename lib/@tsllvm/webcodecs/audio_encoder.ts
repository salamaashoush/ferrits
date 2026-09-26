// `AudioEncoder`: `AudioData` in, `EncodedAudioChunk` out, over the Opus
// encoder `runtime/codec_audio_encode.c` holds.
//
// Chrome's `EncoderBase`: what the config parses to is decided at the call,
// what the codec can do once the request is worked, and an error closes the
// encoder from a task of its own. Opus is the one codec a page on Linux
// encodes; the others parse and are not supported, as there.

import * as raw from "tsllvm:webcodecs/raw";

import { AudioData } from "./audio_data.ts";
import type { AudioDecoderConfig } from "./audio_decoder.ts";
import { domException } from "./buffers.ts";
import { EncodedAudioChunk } from "./chunk.ts";
import { enforceRange, enumMember, nested } from "./idl.ts";
import {
  type CodecState,
  type WebCodecsErrorCallback,
  abortError,
  closedError,
  prefix,
  report,
  unconfiguredError,
} from "./codec.ts";

export type BitrateMode = "constant" | "variable";
export type OpusBitstreamFormat = "opus" | "ogg";
export type OpusSignal = "auto" | "music" | "voice";
export type OpusApplication = "voip" | "audio" | "lowdelay";
export type AacBitstreamFormat = "aac" | "adts";

export interface OpusEncoderConfig {
  format?: OpusBitstreamFormat;
  signal?: OpusSignal;
  application?: OpusApplication;
  frameDuration?: number;
  complexity?: number;
  packetlossperc?: number;
  useinbandfec?: boolean;
  usedtx?: boolean;
}

export interface AacEncoderConfig {
  format?: AacBitstreamFormat;
}

export interface FlacEncoderConfig {
  blockSize?: number;
  compressLevel?: number;
}

export interface AudioEncoderConfig {
  codec: string;
  sampleRate: number;
  numberOfChannels: number;
  bitrate?: number;
  bitrateMode?: BitrateMode;
  opus?: OpusEncoderConfig;
  aac?: AacEncoderConfig;
  flac?: FlacEncoderConfig;
}

export interface EncodedAudioChunkMetadata {
  decoderConfig?: AudioDecoderConfig;
}

export interface AudioEncoderSupport {
  supported: boolean;
  config: AudioEncoderConfig;
}

export interface AudioEncoderInit {
  output: (output: EncodedAudioChunk, metadata?: EncodedAudioChunkMetadata) => void;
  error: WebCodecsErrorCallback;
}

const OWNER = "AudioEncoder";
const DEFAULT_COMPLEXITY = 9;
const MIN_BITRATE = 6000;
const MAX_CHANNELS = 32;
const MIN_RATE = 3000;
const MAX_RATE = 768000;

// libopus's constants for the options that name one.
const OPUS_AUTO = -1000;
function signalOf(signal: OpusSignal): number {
  return signal === "music" ? 3002 : signal === "voice" ? 3001 : OPUS_AUTO;
}

function applicationOf(application: OpusApplication): number {
  return application === "voip" ? 2048 : application === "lowdelay" ? 2051 : 2049;
}

// What Chrome's parser makes of a codec string: Opus, a codec it knows and
// has no encoder for here, or nothing.
const OPUS = 1;
const OTHER = 2;
const UNKNOWN = 0;

function codecOf(codec: string): number {
  if (codec === "opus") return OPUS;
  if (codec === "flac" || codec === "vorbis" || codec === "mp3" || codec === "mp4a.40.2" || codec === "mp4a.40.02" ||
      codec === "mp4a.40.5" || codec === "mp4a.40.05" || codec === "mp4a.40.29" || codec === "mp4a.66" ||
      codec === "mp4a.67" || codec === "mp4a.68" || codec === "mp4a.69" || codec === "mp4a.6B" || codec === "mp4a.6b" ||
      codec === "ulaw" || codec === "alaw") return OTHER;
  return UNKNOWN;
}

interface Parsed {
  config: AudioEncoderConfig;
  codec: number;
  frameDuration: number;
  complexity: number;
  packetLoss: number;
  fec: boolean;
  dtx: boolean;
  signal: number;
  application: number;
}

// `ParseConfigStatic`: what `configure` and `isConfigSupported` throw for.
function parse(config: AudioEncoderConfig, method: string): Parsed {
  const at = prefix(method, OWNER);
  if (config.codec.trim().length === 0) throw new TypeError(`${at}Invalid codec; codec is required.`);
  const codec = codecOf(config.codec);
  const opus = config.opus ?? {};
  const parsed: Parsed = {
    config, codec, frameDuration: 20000, complexity: DEFAULT_COMPLEXITY, packetLoss: 0, fec: false, dtx: false,
    signal: OPUS_AUTO, application: applicationOf("audio"),
  };
  if (codec === UNKNOWN) return parsed;
  if (config.numberOfChannels === 0) {
    throw new TypeError(`${at}Invalid channel count; channel count must be non-zero, received 0.`);
  }
  if (config.sampleRate === 0) throw new TypeError(`${at}Invalid sample rate; sample rate must be non-zero, received 0.`);
  const bitrate = config.bitrate;
  if (bitrate !== undefined && bitrate > 2147483647) {
    throw new TypeError(`${at}Bitrate is too large; expected at most 2147483647, received ${bitrate}`);
  }
  if (codec !== OPUS) return parsed;
  const complexity = opus.complexity ?? DEFAULT_COMPLEXITY;
  if (complexity > 10) {
    throw new TypeError(`${at}The Opus complexity provided (${complexity}) is greater than the maximum bound (10).`);
  }
  const loss = opus.packetlossperc ?? 0;
  if (loss > 100) {
    throw new TypeError(`${at}The Opus packetlossperc provided (${loss}) is greater than the maximum bound (100).`);
  }
  const duration = opus.frameDuration ?? 20000;
  if (duration < 2500 || duration > 120000) {
    throw new TypeError(`${at}The Opus frameDuration provided (${duration}) is outside the range [2500, 120000].`);
  }
  if (duration % 2500 !== 0) {
    throw new TypeError(`${at}Invalid Opus frameDuration; expected a multiple of 2500, received ${duration}.`);
  }
  if (opus.format === "ogg") throw domException("NotSupportedError", `${at}Opus Ogg format is unsupported`);
  parsed.frameDuration = duration;
  parsed.complexity = complexity;
  parsed.packetLoss = loss;
  parsed.fec = opus.useinbandfec ?? false;
  parsed.dtx = opus.usedtx ?? false;
  parsed.signal = signalOf(opus.signal ?? "auto");
  parsed.application = applicationOf(opus.application ?? "audio");
  return parsed;
}

// `VerifyCodecSupportStatic`: why the codec cannot take the config, or null.
// A codec string Chrome cannot parse leaves the channels and the rate unread,
// so it is the channel count that is refused first.
function unsupported(p: Parsed): string | null {
  const config = p.config;
  const channels = p.codec === UNKNOWN ? 0 : config.numberOfChannels;
  const rate = p.codec === UNKNOWN ? 0 : config.sampleRate;
  if (channels < 1 || channels > MAX_CHANNELS) {
    return `Unsupported channel count; expected range from 1 to ${MAX_CHANNELS}, received ${channels}.`;
  }
  if (rate < MIN_RATE || rate > MAX_RATE) {
    return `Unsupported sample rate; expected range from ${MIN_RATE} to ${MAX_RATE}, received ${rate}.`;
  }
  if (p.codec === OTHER) return "Unsupported codec type.";
  if (config.numberOfChannels > 2) {
    return `Too many channels for Opus encoder; expected at most 2, received ${config.numberOfChannels}.`;
  }
  if (config.bitrate !== undefined && config.bitrate < MIN_BITRATE) {
    return `Opus bitrate is too low; expected at least ${MIN_BITRATE}, received ${config.bitrate}.`;
  }
  return null;
}

const DICT = "AudioEncoderConfig";
const OPUS_DICT = "OpusEncoderConfig";
const U32 = 4294967295;
const I53 = 9007199254740991;

// Web IDL's reading of the dictionary, member by member in code point order
// and each inner dictionary under its outer member, before anything else
// looks at it; what comes back is the dictionary as converted, integers
// truncated. Chrome's own IDL has the channel count an `unsigned short` and
// no `flac` member at all, so neither is read the way the standard's says.
function readConfig(config: AudioEncoderConfig, where: string): AudioEncoderConfig {
  const aac = config.aac;
  if (aac !== undefined && aac.format !== undefined) {
    enumMember(aac.format, ["aac", "adts"], "format", "AacEncoderConfig", "AacBitstreamFormat", nested(where, "aac", DICT));
  }
  const bitrate = config.bitrate === undefined ? undefined
    : enforceRange(config.bitrate, "bitrate", DICT, "unsigned long long", 0, I53, where);
  if (config.bitrateMode !== undefined) {
    enumMember(config.bitrateMode, ["constant", "variable"], "bitrateMode", DICT, "BitrateMode", where);
  }
  const channels = enforceRange(config.numberOfChannels, "numberOfChannels", DICT, "unsigned short", 0, 65535, where);
  let opus = config.opus;
  if (opus !== undefined) {
    const at = nested(where, "opus", DICT);
    if (opus.application !== undefined) {
      enumMember(opus.application, ["voip", "audio", "lowdelay"], "application", OPUS_DICT, "OpusApplication", at);
    }
    const complexity = opus.complexity === undefined ? undefined
      : enforceRange(opus.complexity, "complexity", OPUS_DICT, "unsigned long", 0, U32, at);
    if (opus.format !== undefined) enumMember(opus.format, ["opus", "ogg"], "format", OPUS_DICT, "OpusBitstreamFormat", at);
    const duration = opus.frameDuration === undefined ? undefined
      : enforceRange(opus.frameDuration, "frameDuration", OPUS_DICT, "unsigned long long", 0, I53, at);
    const loss = opus.packetlossperc === undefined ? undefined
      : enforceRange(opus.packetlossperc, "packetlossperc", OPUS_DICT, "unsigned long", 0, U32, at);
    if (opus.signal !== undefined) enumMember(opus.signal, ["auto", "music", "voice"], "signal", OPUS_DICT, "OpusSignal", at);
    opus = {
      ...opus,
      ...(complexity !== undefined ? { complexity } : {}),
      ...(duration !== undefined ? { frameDuration: duration } : {}),
      ...(loss !== undefined ? { packetlossperc: loss } : {}),
    };
  }
  const rate = enforceRange(config.sampleRate, "sampleRate", DICT, "unsigned long", 0, U32, where);
  return {
    ...config,
    ...(bitrate !== undefined ? { bitrate } : {}),
    numberOfChannels: channels,
    ...(opus !== undefined ? { opus } : {}),
    sampleRate: rate,
  };
}

// `CopyConfig`, whose members come out in code point order, `bitrateMode`
// always, and an Opus dictionary with every default filled in.
function copyConfig(config: AudioEncoderConfig): AudioEncoderConfig {
  const aac = config.aac, opus = config.opus, bitrate = config.bitrate;
  return {
    ...(aac !== undefined ? { aac: { format: aac.format ?? "aac" } } : {}),
    ...(bitrate !== undefined ? { bitrate } : {}),
    bitrateMode: config.bitrateMode ?? "variable",
    codec: config.codec,
    numberOfChannels: config.numberOfChannels,
    ...(opus !== undefined ? {
      opus: {
        application: opus.application ?? "audio",
        complexity: opus.complexity ?? DEFAULT_COMPLEXITY,
        format: opus.format ?? "opus",
        frameDuration: opus.frameDuration ?? 20000,
        packetlossperc: opus.packetlossperc ?? 0,
        signal: opus.signal ?? "auto",
        usedtx: opus.usedtx ?? false,
        useinbandfec: opus.useinbandfec ?? false,
      },
    } : {}),
    sampleRate: config.sampleRate,
  };
}

const CONFIGURE = 0;
const ENCODE = 1;
const FLUSH = 2;

interface Request {
  type: number;
  generation: number;
  parsed: Parsed | null;
  data: AudioData | null;
  resolve: (() => void) | null;
  reject: ((error: DOMException) => void) | null;
}

function request(type: number, generation: number): Request {
  return { type, generation, parsed: null, data: null, resolve: null, reject: null };
}

export class AudioEncoder extends EventTarget {
  _state: CodecState = "unconfigured";
  _output: ((output: EncodedAudioChunk, metadata?: EncodedAudioChunkMetadata) => void) | null;
  _error: WebCodecsErrorCallback | null;
  _requests: Request[] = [];
  _pending = 0;
  _generation = 0;
  _active: Parsed | null = null;
  _codec: MediaValue | null = null;
  _firstOutput = false;
  _working = false;
  _dequeueOwed = false;
  _ondequeue: ((event: Event) => void) | null = null;
  _ondequeueListening = false;

  constructor(init: AudioEncoderInit) {
    super();
    this._output = init.output;
    this._error = init.error;
  }

  get state(): CodecState { return this._state; }
  get encodeQueueSize(): number { return this._pending; }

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

  configure(given: AudioEncoderConfig): void {
    const config = readConfig(given, prefix("configure", OWNER));
    if (this._state === "closed") throw closedError("configure", "configure", OWNER);
    const parsed = parse(config, "configure");
    // A config Chrome can apply to the encoder it has changes nothing.
    const active = this._active;
    const same = active !== null && this._state === "configured" && active.codec === parsed.codec &&
      active.config.numberOfChannels === config.numberOfChannels && active.config.bitrate === config.bitrate &&
      active.config.sampleRate === config.sampleRate;
    if (same) return;
    this._state = "configured";
    const r = request(CONFIGURE, this._generation);
    r.parsed = parsed;
    this._push(r);
  }

  encode(data: AudioData): void {
    if (this._state === "closed") throw closedError("encode", "encode", OWNER);
    if (this._state === "unconfigured") throw unconfiguredError("encode", OWNER);
    if (data.format === null) throw new TypeError(`${prefix("encode", OWNER)}Cannot encode closed input.`);
    const r = request(ENCODE, this._generation);
    r.data = data.clone();
    this._pending++;
    this._push(r);
  }

  flush(): Promise<void> {
    if (this._state === "closed") return Promise.reject(closedError("flush", "flush", OWNER));
    if (this._state === "unconfigured") return Promise.reject(unconfiguredError("flush", OWNER));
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
    this._state = "unconfigured";
    this._resetInternal(abortError(false));
  }

  close(): void {
    if (this._state === "closed") throw closedError("close", "close", OWNER);
    this._state = "closed";
    this._resetInternal(abortError(true));
    this._output = null;
    this._error = null;
  }

  static isConfigSupported(given: AudioEncoderConfig): Promise<AudioEncoderSupport> {
    let config: AudioEncoderConfig;
    let parsed: Parsed;
    try {
      config = readConfig(given, prefix("isConfigSupported", OWNER));
      parsed = parse(config, "isConfigSupported");
    } catch (e) {
      return Promise.reject(e);
    }
    return Promise.resolve({ supported: unsupported(parsed) === null, config: copyConfig(config) });
  }

  _push(r: Request): void {
    this._requests.push(r);
    if (!this._working) {
      this._working = true;
      setImmediate(() => this._work());
    }
  }

  _work(): void {
    this._working = false;
    while (this._requests.length > 0 && this._state !== "closed") {
      const r = this._requests.shift()!;
      if (r.generation !== this._generation) continue;
      if (r.type === CONFIGURE) {
        if (!this._configure(r.parsed!)) return;
      } else if (r.type === ENCODE) {
        this._pending--;
        this._scheduleDequeue();
        if (!this._encode(r.data!)) return;
      } else if (r.type === FLUSH) {
        const codec = this._codec;
        if (codec !== null && raw.opusFlush(codec) === 0) {
          this._handleError(domException("EncodingError", "Flushing error."));
          return;
        }
        this._deliver();
        if (r.resolve !== null) r.resolve();
      }
    }
  }

  _configure(parsed: Parsed): boolean {
    const why = unsupported(parsed);
    if (why !== null) {
      this._handleError(domException("NotSupportedError", why));
      return false;
    }
    const config = parsed.config;
    const options = new Float64Array([
      config.sampleRate,
      config.numberOfChannels,
      config.bitrate ?? -1,
      config.bitrateMode === undefined ? -1 : config.bitrateMode === "variable" ? 1 : 0,
      parsed.frameDuration,
      parsed.complexity,
      parsed.packetLoss,
      parsed.fec ? 1 : 0,
      parsed.dtx ? 1 : 0,
      parsed.signal,
      parsed.application,
    ]);
    const codec = raw.opusEncoder(options);
    if (codec === null) {
      this._handleError(domException("OperationError", "Encoder creation error."));
      return false;
    }
    this._codec = codec;
    this._active = parsed;
    this._firstOutput = true;
    return true;
  }

  _encode(data: AudioData): boolean {
    const codec = this._codec;
    const active = this._active;
    if (codec === null || active === null) return true;
    if (data.numberOfChannels !== active.config.numberOfChannels || data.sampleRate !== active.config.sampleRate) {
      data.close();
      this._handleError(domException("EncodingError", "Input audio buffer is incompatible with codec parameters"));
      return false;
    }
    const frames = data.numberOfFrames;
    const planes = data._floats();
    const all = new Float32Array(frames * planes.length);
    for (let c = 0; c < planes.length; c++) all.set(planes[c]!, c * frames);
    const ok = raw.opusEncode(codec, all, frames, data.timestamp) !== 0;
    data.close();
    if (!ok) {
      this._handleError(domException("EncodingError", "Encoding error."));
      return false;
    }
    this._deliver();
    return true;
  }

  // Every packet the codec made, each with the metadata Chrome gives it: the
  // decoder's config on the first after a configure and on the one that
  // carries the description.
  _deliver(): void {
    const codec = this._codec;
    const active = this._active;
    if (codec === null || active === null) return;
    const meta = new Float64Array(3);
    const generation = this._generation;
    for (;;) {
      const size = raw.encodedNext(codec, meta);
      if (size === 0) break;
      const bytes = new Uint8Array(size);
      raw.encodedTake(codec, bytes);
      if (generation !== this._generation || this._state !== "configured") continue;
      const chunk = new EncodedAudioChunk({
        type: "key", timestamp: meta[0] ?? 0, duration: meta[1] ?? 0, data: bytes, transfer: [bytes.buffer],
      });
      const metadata: EncodedAudioChunkMetadata = {};
      const described = (meta[2] ?? 0) !== 0;
      if (this._firstOutput || described) {
        this._firstOutput = false;
        const rate = active.config.sampleRate;
        const decoderConfig: AudioDecoderConfig = {
          codec: active.config.codec,
          sampleRate: rate === 8000 || rate === 12000 || rate === 16000 || rate === 24000 ? rate : 48000,
          numberOfChannels: active.config.numberOfChannels,
        };
        if (described) {
          const head = new Uint8Array(19);
          raw.opusDescription(codec, head);
          decoderConfig.description = head.buffer;
        }
        metadata.decoderConfig = decoderConfig;
      }
      const callback = this._output;
      if (callback !== null) {
        try {
          callback(chunk, metadata);
        } catch (e) {
          report(e);
        }
      }
    }
  }

  _scheduleDequeue(): void {
    if (this._dequeueOwed) return;
    this._dequeueOwed = true;
    setImmediate(() => {
      this._dequeueOwed = false;
      this.dispatchEvent(new Event("dequeue"));
    });
  }

  // `ResetInternal`: every request waiting is rejected or dropped, the queue
  // size goes to zero, and the codec goes.
  _resetInternal(error: DOMException): void {
    this._generation++;
    const passed = this._requests;
    this._requests = [];
    for (const r of passed) {
      if (r.reject !== null) r.reject(error);
      if (r.data !== null) r.data.close();
    }
    if (this._pending > 0) {
      this._pending = 0;
      this._scheduleDequeue();
    }
    this._codec = null;
    this._active = null;
  }

  // `HandleError`: the encoder is closed for good and the error callback is
  // told, after everything waiting is rejected with the same error.
  _handleError(error: DOMException): void {
    if (this._state === "closed") return;
    const callback = this._error;
    this._state = "closed";
    this._resetInternal(error);
    this._output = null;
    this._error = null;
    if (callback !== null) {
      try {
        callback(error);
      } catch (e) {
        report(e);
      }
    }
  }
}
