// `VideoDecoder`: encoded chunks in, `VideoFrame` out, over libvpx and dav1d
// in `runtime/codec_video.c`, behind the control queue `decoder.ts` is.

import * as raw from "tsllvm:webcodecs/raw";

import { type AllowSharedBufferSource, bytesOf, domException } from "./buffers.ts";
import { EncodedVideoChunk } from "./chunk.ts";
import { type WebCodecsErrorCallback, prefix } from "./codec.ts";
import { VideoColorSpace, colorSpaceOf, enumMember, type VideoColorSpaceInit } from "./color_space.ts";
import { DecoderTemplate } from "./decoder.ts";
import {
  AV1,
  type MediaColor,
  type VideoType,
  colorSpaceFromMedia,
  decoderSupported,
  gfxValid,
  mediaColorOf,
  parseVideoCodec,
} from "./video_codec.ts";
import { FORMATS, VideoFrame } from "./video_frame.ts";

export type HardwareAcceleration = "no-preference" | "prefer-hardware" | "prefer-software";

export interface VideoDecoderConfig {
  codec: string;
  description?: AllowSharedBufferSource;
  codedWidth?: number;
  codedHeight?: number;
  displayAspectWidth?: number;
  displayAspectHeight?: number;
  colorSpace?: VideoColorSpaceInit;
  hardwareAcceleration?: HardwareAcceleration;
  optimizeForLatency?: boolean;
  rotation?: number;
  flip?: boolean;
}

export interface VideoDecoderSupport {
  supported: boolean;
  config: VideoDecoderConfig;
}

export type VideoFrameOutputCallback = (output: VideoFrame) => void;

export interface VideoDecoderInit {
  output: VideoFrameOutputCallback;
  error: WebCodecsErrorCallback;
}

const OWNER = "VideoDecoder";
const DICT = "VideoDecoderConfig";
const ACCELERATIONS: HardwareAcceleration[] = ["no-preference", "prefer-hardware", "prefer-software"];

// Web IDL's reading of the dictionary, member by member in code point order,
// before anything else looks at it.
function readConfig(config: VideoDecoderConfig, where: string): void {
  const unsigned = (value: number | undefined, member: string): void => {
    if (value === undefined) return;
    if (!Number.isFinite(value)) {
      throw new TypeError(`${where}Failed to read the '${member}' property from '${DICT}': Value is not a finite number.`);
    }
    const n = Math.trunc(value);
    if (n < 0 || n > 4294967295) {
      throw new TypeError(`${where}Failed to read the '${member}' property from '${DICT}': Value is outside the 'unsigned long' value range.`);
    }
  };
  unsigned(config.codedHeight, "codedHeight");
  unsigned(config.codedWidth, "codedWidth");
  if (config.colorSpace !== undefined) colorSpaceOf(config.colorSpace, where);
  unsigned(config.displayAspectHeight, "displayAspectHeight");
  unsigned(config.displayAspectWidth, "displayAspectWidth");
  if (config.hardwareAcceleration !== undefined) {
    enumMember(config.hardwareAcceleration, ACCELERATIONS, "hardwareAcceleration", DICT, "HardwareAcceleration", where);
  }
}

// `IsValidVideoDecoderConfig`: what `configure` and `isConfigSupported`
// throw a `TypeError` for, or null.
function invalid(config: VideoDecoderConfig): string | null {
  if (config.codec.trim().length === 0) return "Invalid codec; codec is required.";
  if (config.description !== undefined && bytesOf(config.description) === null) {
    return "Invalid config, description is detached.";
  }
  const w = config.codedWidth, h = config.codedHeight;
  if (w !== undefined || h !== undefined) {
    if (w === undefined) return "Invalid config, codedHeight specified without codedWidth.";
    if (h === undefined) return "Invalid config, codedWidth specified without codedHeight.";
    if (Math.trunc(w) === 0 || Math.trunc(h) === 0) return `Invalid coded size (${Math.trunc(w)}, ${Math.trunc(h)}).`;
  }
  const aw = config.displayAspectWidth, ah = config.displayAspectHeight;
  if (aw !== undefined || ah !== undefined) {
    if (aw === undefined) return "Invalid config, displayAspectHeight specified without displayAspectWidth.";
    if (ah === undefined) return "Invalid config, displayAspectWidth specified without displayAspectHeight.";
    if (Math.trunc(aw) === 0 || Math.trunc(ah) === 0) {
      return `Invalid display aspect (${Math.trunc(aw)}, ${Math.trunc(ah)}).`;
    }
  }
  return null;
}

// `CopyConfig`, in the order a dictionary's members come out: every member
// the program gave, and the four with defaults whether it gave them or not.
function copyConfig(config: VideoDecoderConfig): VideoDecoderConfig {
  const copy: VideoDecoderConfig = { codec: config.codec };
  if (config.codedHeight !== undefined) copy.codedHeight = Math.trunc(config.codedHeight);
  if (config.codedWidth !== undefined) copy.codedWidth = Math.trunc(config.codedWidth);
  if (config.colorSpace !== undefined) copy.colorSpace = new VideoColorSpace(config.colorSpace).toJSON();
  const description = config.description;
  if (description !== undefined) {
    const bytes = bytesOf(description);
    if (bytes !== null) copy.description = bytes.slice().buffer;
  }
  if (config.displayAspectHeight !== undefined) copy.displayAspectHeight = Math.trunc(config.displayAspectHeight);
  if (config.displayAspectWidth !== undefined) copy.displayAspectWidth = Math.trunc(config.displayAspectWidth);
  copy.flip = config.flip ?? false;
  copy.hardwareAcceleration = config.hardwareAcceleration ?? "no-preference";
  if (config.optimizeForLatency !== undefined) copy.optimizeForLatency = config.optimizeForLatency;
  copy.rotation = config.rotation ?? 0;
  return copy;
}

// The quarter turns `media::VideoTransformation` snaps a rotation to.
function quarterTurns(rotation: number): number {
  const bounded = Math.trunc(Math.floor(rotation) % 360);
  return (Math.trunc((bounded + 360 + 45) / 90) % 4) * 90;
}

// `VideoAspectRatio::DAR(...).GetNaturalSize`: the visible size grown in one
// direction to the display aspect.
function naturalSize(config: VideoDecoderConfig, width: number, height: number): [number, number] {
  const aw = config.displayAspectWidth, ah = config.displayAspectHeight;
  if (aw === undefined || ah === undefined) return [width, height];
  const aspect = Math.trunc(ah) === 0 ? 0 : Math.trunc(aw) / Math.trunc(ah);
  if (!(aspect > 0) || !Number.isFinite(aspect)) return [width, height];
  let w = width, h = height;
  if (aspect >= w / h) w = h * aspect;
  else h = w / aspect;
  w = Math.round(w);
  h = Math.round(h);
  if (w < 1 || w > 2147483647 || h < 1 || h > 2147483647) return [width, height];
  return [w, h];
}

export class VideoDecoder extends DecoderTemplate<VideoDecoderConfig, EncodedVideoChunk, VideoFrame> {
  _codec: MediaValue | null = null;
  _type: VideoType | null = null;
  _config: VideoDecoderConfig | null = null;
  // Each chunk's duration by its timestamp, which an output takes when one
  // with its timestamp comes out, as `MakeOutput` looks it up.
  _durations: [number, number | null][] = [];
  // The codec the last `configure` named, which `decode` checks a key frame
  // against before that configuration has been worked, as `pending_codec_`.
  _keyCodec = 0;

  constructor(init: VideoDecoderInit) {
    super(init.output, init.error);
  }

  static isConfigSupported(config: VideoDecoderConfig): Promise<VideoDecoderSupport> {
    const where = prefix("isConfigSupported", OWNER);
    try {
      readConfig(config, where);
    } catch (e) {
      return Promise.reject(e);
    }
    const why = invalid(config);
    if (why !== null) return Promise.reject(new TypeError(where + why));
    const copy = copyConfig(config);
    const type = parseVideoCodec(config.codec);
    if (type === null || config.hardwareAcceleration === "prefer-hardware") {
      return Promise.resolve({ supported: false, config: copy });
    }
    // The colour space the codec string names decides support, whatever
    // the configuration's own says.
    return Promise.resolve({ supported: decoderSupported(type), config: copy });
  }

  configure(config: VideoDecoderConfig): void {
    readConfig(config, prefix("configure", OWNER));
    super.configure(config);
    this._keyCodec = parseVideoCodec(config.codec)?.codec ?? 0;
  }

  _name(): string { return OWNER; }
  _invalid(config: VideoDecoderConfig): string | null { return invalid(config); }
  _copy(config: VideoDecoderConfig): VideoDecoderConfig { return copyConfig(config); }

  _refusal(config: VideoDecoderConfig): string | null {
    return parseVideoCodec(config.codec) === null ? "Unknown or ambiguous codec name." : null;
  }

  _openError(): DOMException {
    return domException("OperationError",
      "Unsupported configuration. Check isConfigSupported() prior to calling configure().");
  }

  // `MakeInput`'s check, which asks the codec's own parser whether the
  // chunk is what its type says.
  _keyError(chunk: EncodedVideoChunk, verify: boolean): string | null {
    if (!verify) return null;
    const where = prefix("decode", OWNER);
    if (chunk.type !== "key") return `${where}A key frame is required after configure() or flush().`;
    const codec = this._keyCodec;
    if (codec !== 0 && raw.videoKeyFrame(codec, chunk._bytes) === 0) {
      return `${where}An EncodedVideoChunk was marked as type \`key\` but wasn't a key frame. A key frame is ` +
        "required after configure() or flush().";
    }
    return null;
  }

  _open(config: VideoDecoderConfig): boolean {
    const type = parseVideoCodec(config.codec);
    if (type === null || !decoderSupported(type)) return false;
    const [width, height] = this._hint(config);
    const codec = raw.videoDecoder(type.codec, width, height, config.optimizeForLatency === true ? 1 : 0);
    if (codec === null) return false;
    this._codec = codec;
    this._type = type;
    this._config = config;
    this._durations = [];
    return true;
  }

  // The coded size a configuration hints at, 720p where it gives none.
  _hint(config: VideoDecoderConfig): [number, number] {
    if (config.codedWidth !== undefined && config.codedHeight !== undefined) {
      return [Math.trunc(config.codedWidth), Math.trunc(config.codedHeight)];
    }
    return [1280, 720];
  }

  _drain(config: VideoDecoderConfig): boolean {
    const codec = this._codec;
    if (codec === null) return true;
    const [width, height] = this._hint(config);
    const ok = raw.videoFlush(codec, width, height, config.optimizeForLatency === true ? 1 : 0) !== 0;
    this._deliver(codec, this._generation);
    return ok;
  }

  _resetCodec(): void {
    const codec = this._codec;
    if (codec !== null) raw.videoReset(codec);
    this._durations = [];
  }

  _closeCodec(): void {
    this._codec = null;
  }

  _decodeChunk(chunk: EncodedVideoChunk): boolean {
    const codec = this._codec;
    if (codec === null) return true;
    if (chunk.byteLength === 0) {
      this._shutdown(domException("EncodingError", "Null or empty decoder buffer."));
      return false;
    }
    this._durations.push([chunk.timestamp, chunk.duration]);
    const generation = this._generation;
    const ok = raw.videoDecode(codec, chunk._bytes, chunk.timestamp) !== 0;
    this._deliver(codec, generation);
    if (!ok) {
      this._shutdown(domException("EncodingError", "Decoding error."));
      return false;
    }
    return true;
  }

  // Every picture the codec has made, as the frames `MakeOutput` hands on.
  _deliver(codec: MediaValue, generation: number): void {
    const meta = new Float64Array(16);
    for (;;) {
      const size = raw.videoNext(codec, meta);
      if (size === 0) break;
      const bytes = new Uint8Array(size);
      raw.videoTake(codec, bytes);
      const frame = this._frame(bytes, meta);
      if (frame !== null) this._emit(frame, generation);
    }
  }

  _frame(bytes: Uint8Array, meta: Float64Array): VideoFrame | null {
    const config = this._config, type = this._type;
    if (config === null || type === null) return null;
    const format = FORMATS[meta[0] ?? 0] ?? "I420";
    const width = meta[3] ?? 0, height = meta[4] ?? 0;
    const timestamp = meta[15] ?? 0;
    const bitstream: MediaColor = { primaries: meta[11] ?? 2, transfer: meta[12] ?? 2, matrix: meta[13] ?? 2, range: meta[14] ?? 0 };
    const configColor = config.colorSpace !== undefined ? mediaColorOf(config.colorSpace) : type.color;
    // libvpx's frames take the configuration's colour space where it is a
    // whole one; dav1d's take the bitstream's where that is.
    let color: MediaColor;
    if (type.codec === AV1) color = gfxValid(bitstream) ? bitstream : configColor;
    else color = gfxValid(configColor) ? configColor : bitstream;
    const [nw, nh] = naturalSize(config, width, height);
    // `MakeOutput`: the duration of the chunk with this timestamp, and every
    // chunk before it dropped, frames coming out in presentation order.
    let duration: number | undefined = undefined;
    const at = this._durations.findIndex(([ts]) => ts === timestamp);
    if (at >= 0) {
      const d = this._durations[at]![1];
      if (d !== null && d !== 0) duration = d;
      this._durations.splice(0, at + 1);
    }
    return new VideoFrame(bytes, {
      format,
      codedWidth: meta[1] ?? width,
      codedHeight: meta[2] ?? height,
      timestamp,
      duration,
      layout: [
        { offset: meta[5] ?? 0, stride: meta[8] ?? 0 },
        { offset: meta[6] ?? 0, stride: meta[9] ?? 0 },
        { offset: meta[7] ?? 0, stride: meta[10] ?? 0 },
      ],
      visibleRect: { x: 0, y: 0, width, height },
      displayWidth: nw,
      displayHeight: nh,
      rotation: quarterTurns(config.rotation ?? 0),
      flip: config.flip ?? false,
      colorSpace: colorSpaceFromMedia(color).toJSON(),
      transfer: [bytes.buffer],
    });
  }
}
