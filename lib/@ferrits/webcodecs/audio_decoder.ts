// `AudioDecoder`: encoded chunks in, `AudioData` out, over the codecs
// `runtime/codec_audio.c` holds, behind the control queue `decoder.ts` is.

import * as raw from "ferrits:webcodecs/raw";

import { AudioData, type AudioSampleFormat } from "./audio_data.ts";
import { type AllowSharedBufferSource, bytesOf, domException } from "./buffers.ts";
import { EncodedAudioChunk } from "./chunk.ts";
import { type WebCodecsErrorCallback, prefix } from "./codec.ts";
import { DecoderTemplate } from "./decoder.ts";
import { enforceRange } from "./idl.ts";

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
  if (config.codec === "vorbis" && config.description === undefined) {
    return "Invalid config; description is required.";
  }
  if (config.description !== undefined && bytesOf(config.description) === null) {
    return "Invalid config; description is detached.";
  }
  return null;
}

// Web IDL's reading of the dictionary, member by member in code point order,
// before anything else looks at it; what comes back is the dictionary as
// converted, its integers truncated.
function readConfig(config: AudioDecoderConfig, where: string): AudioDecoderConfig {
  const channels = enforceRange(config.numberOfChannels, "numberOfChannels", "AudioDecoderConfig", "unsigned long", 0,
    4294967295, where);
  const rate = enforceRange(config.sampleRate, "sampleRate", "AudioDecoderConfig", "unsigned long", 0, 4294967295, where);
  return { ...config, numberOfChannels: channels, sampleRate: rate };
}

// `CopyConfig`, whose members come out in code point order.
function copyConfig(config: AudioDecoderConfig): AudioDecoderConfig {
  const description = config.description;
  const bytes = description === undefined ? null : bytesOf(description);
  return {
    codec: config.codec,
    ...(bytes !== null && bytes.byteLength > 0 ? { description: bytes.slice().buffer } : {}),
    numberOfChannels: config.numberOfChannels,
    sampleRate: config.sampleRate,
  };
}

export class AudioDecoder extends DecoderTemplate<AudioDecoderConfig, EncodedAudioChunk, AudioData> {
  _codec: MediaValue | null = null;

  constructor(init: AudioDecoderInit) {
    super(init.output, init.error);
  }

  static isConfigSupported(given: AudioDecoderConfig): Promise<AudioDecoderSupport> {
    let config: AudioDecoderConfig;
    try {
      config = readConfig(given, prefix("isConfigSupported", OWNER));
    } catch (e) {
      return Promise.reject(e);
    }
    const why = invalid(config);
    if (why !== null) return Promise.reject(new TypeError(prefix("isConfigSupported", OWNER) + why));
    const codec = codecOf(config.codec);
    return Promise.resolve({ supported: codec !== UNKNOWN, config: copyConfig(config) });
  }

  configure(config: AudioDecoderConfig): void {
    super.configure(readConfig(config, prefix("configure", OWNER)));
  }

  _name(): string { return OWNER; }
  _invalid(config: AudioDecoderConfig): string | null { return invalid(config); }
  _copy(config: AudioDecoderConfig): AudioDecoderConfig { return copyConfig(config); }

  _refusal(config: AudioDecoderConfig): string | null {
    if (codecOf(config.codec) === UNKNOWN) return "Unknown or ambiguous codec name.";
    if (config.codec === "flac" && config.description === undefined) {
      return "Invalid config; description is required.";
    }
    if (config.codec === "opus" && config.numberOfChannels > 2 && config.description === undefined) {
      return "Invalid config; description is required for multi-channel Opus.";
    }
    if (config.codec === "opus" && config.description !== undefined &&
        (bytesOf(config.description)?.byteLength ?? 0) < 19) {
      return "Invalid config; description is too short.";
    }
    return null;
  }

  _keyError(chunk: EncodedAudioChunk, verify: boolean, _input: Uint8Array | null): string | null {
    return verify && chunk.type !== "key" ? `Failed to execute 'decode' on '${OWNER}'` : null;
  }

  _open(config: AudioDecoderConfig): boolean {
    const description = config.description === undefined ? null : bytesOf(config.description);
    const codec = raw.audioDecoder(codecOf(config.codec), config.sampleRate, config.numberOfChannels,
      description ?? new Uint8Array(0));
    this._codec = codec;
    return codec !== null;
  }

  _openError(): DOMException {
    return domException("NotSupportedError",
      "Unsupported configuration. Check isConfigSupported() prior to calling configure().");
  }

  _drain(config: AudioDecoderConfig): boolean {
    this._closeCodec();
    return this._open(config);
  }

  _resetCodec(): void {
    const codec = this._codec;
    if (codec !== null) raw.audioReset(codec);
  }

  _closeCodec(): void { this._codec = null; }

  _decodeChunk(chunk: EncodedAudioChunk, _input: Uint8Array | null): boolean {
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
      this._emit(output, generation);
    }
    return true;
  }
}
