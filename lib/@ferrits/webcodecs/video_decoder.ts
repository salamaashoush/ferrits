// `VideoDecoder`: encoded chunks in, `VideoFrame` out, over libvpx, dav1d and
// the machine's H.264 decoder in `runtime/codec_video.c`, behind the control
// queue `decoder.ts` is.

import * as raw from "ferrits:webcodecs/raw";

import { type AllowSharedBufferSource, bytesOf, domException } from "./buffers.ts";
import { EncodedVideoChunk } from "./chunk.ts";
import { type WebCodecsErrorCallback, prefix } from "./codec.ts";
import { VideoColorSpace, colorSpaceOf, type VideoColorSpaceInit } from "./color_space.ts";
import { enforceRange, enumMember, nested } from "./idl.ts";
import { AnnexB, parseAvcC } from "./avc.ts";
import { DecoderTemplate } from "./decoder.ts";
import {
  AV1,
  H264,
  type MediaColor,
  RANGE_FULL,
  RANGE_LIMITED,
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
    if (value !== undefined) enforceRange(value, member, DICT, "unsigned long", 0, 4294967295, where);
  };
  unsigned(config.codedHeight, "codedHeight");
  unsigned(config.codedWidth, "codedWidth");
  if (config.colorSpace !== undefined) colorSpaceOf(config.colorSpace, nested(where, "colorSpace", DICT));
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

// `VideoAspectRatio::PAR(...).GetNaturalSize`: the visible size widened by a
// pixel aspect above one and heightened by one below it.
function pixelNaturalSize(width: number, height: number, sarW: number, sarH: number): [number, number] {
  if (!(sarW > 0) || !(sarH > 0) || width <= 0 || height <= 0) return [width, height];
  const aspect = sarW / sarH;
  if (aspect > 1) return [Math.round(width * aspect), height];
  return [width, Math.round(height / aspect)];
}

// `VideoAspectRatio::DAR(...).GetNaturalSize`: the visible size grown in one
// direction to the display aspect. A configuration with none takes the
// stream's pixel aspect where the decoder reports one.
function naturalSize(config: VideoDecoderConfig, width: number, height: number, sarW = 0,
    sarH = 0): [number, number] {
  const aw = config.displayAspectWidth, ah = config.displayAspectHeight;
  if (aw === undefined || ah === undefined) return pixelNaturalSize(width, height, sarW, sarH);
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

// What a page's decoder supports: the table's answer, and for H.264 whether
// the machine's decoder takes the profile, there being no software decoder
// here to fall back on.
function supported(type: VideoType): boolean {
  if (type.codec === H264) return raw.videoSupported(H264, type.profile) !== 0;
  return decoderSupported(type);
}

// Chrome's reading of the colour space FFmpeg puts on an H.264 frame from the
// SPS: a GBR matrix on 4:2:0 is BT.709, any member named is the space with a
// range that is full unless the stream said limited, a full range alone is
// JPEG's, and a space that is not a whole one gives way to the
// configuration's.
function ffmpegColor(bitstream: MediaColor, config: MediaColor): MediaColor {
  let color: MediaColor | null = null;
  if (bitstream.matrix === 0) color = { primaries: 1, transfer: 1, matrix: 1, range: RANGE_LIMITED };
  else if (bitstream.primaries !== 2 || bitstream.transfer !== 2 || bitstream.matrix !== 2) {
    color = { ...bitstream, range: bitstream.range !== RANGE_LIMITED ? RANGE_FULL : RANGE_LIMITED };
  } else if (bitstream.range === RANGE_FULL) color = { primaries: 1, transfer: 13, matrix: 6, range: RANGE_FULL };
  return color !== null && gfxValid(color) ? color : config;
}

export class VideoDecoder extends DecoderTemplate<VideoDecoderConfig, EncodedVideoChunk, VideoFrame> {
  _codec: MediaValue | null = null;
  _type: VideoType | null = null;
  _config: VideoDecoderConfig | null = null;
  // Each chunk's duration by its timestamp, which an output takes when one
  // with its timestamp comes out, as `MakeOutput` looks it up in a map
  // ordered by timestamp.
  _durations: Map<number, number | null> = new Map();
  // The codec the last `configure` named, which `decode` checks a key frame
  // against before that configuration has been worked, as `pending_codec_`.
  _keyCodec = 0;
  // The converter an H.264 stream in the AVC format goes through, made from
  // the last `configure`'s avcC, as blink's `VideoDecoderHelper` is.
  _annexB: AnnexB | null = null;
  // What `videoNext` writes a picture's description into, kept rather than
  // made again for every frame.
  _meta = new Float64Array(18);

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
    return Promise.resolve({ supported: supported(type), config: copy });
  }

  configure(config: VideoDecoderConfig): void {
    readConfig(config, prefix("configure", OWNER));
    super.configure(config);
    this._keyCodec = parseVideoCodec(config.codec)?.codec ?? 0;
    this._annexB = null;
    const description = config.description === undefined ? null : bytesOf(config.description);
    if (this._keyCodec === H264 && description !== null && description.length > 0) {
      const avc = parseAvcC(description);
      if (avc !== null) this._annexB = new AnnexB(avc);
    }
  }

  _name(): string { return OWNER; }
  _invalid(config: VideoDecoderConfig): string | null { return invalid(config); }
  _copy(config: VideoDecoderConfig): VideoDecoderConfig { return copyConfig(config); }

  _refusal(config: VideoDecoderConfig): string | null {
    const type = parseVideoCodec(config.codec);
    if (type === null) return "Unknown or ambiguous codec name.";
    const description = config.description === undefined ? null : bytesOf(config.description);
    if (type.codec === H264 && description !== null && description.length > 0 && parseAvcC(description) === null) {
      return "Failed to parse avcC.";
    }
    return null;
  }

  _openError(): DOMException {
    return domException("OperationError",
      "Unsupported configuration. Check isConfigSupported() and separately verify the description (if required) prior to calling configure().");
  }

  // `MakeInput`'s conversion of an AVC-format H.264 chunk into Annex B,
  // with the parameter sets before the first chunk a key frame is checked
  // for.
  _makeInput(chunk: EncodedVideoChunk, verify: boolean): [Uint8Array | null, string | null] {
    const converter = this._annexB;
    if (converter === null) return [null, null];
    const size = converter.size(chunk._bytes, verify);
    if (size === 0) return [null, "Unable to determine size of bitstream buffer."];
    const converted = converter.convert(chunk._bytes, verify, size);
    return converted === null ? [null, "Unable to convert NALU to byte stream."] : [converted, null];
  }

  // `MakeInput`'s check, which asks the codec's own parser whether the
  // chunk is what its type says.
  _keyError(chunk: EncodedVideoChunk, verify: boolean, input: Uint8Array | null): string | null {
    if (!verify) return null;
    const where = prefix("decode", OWNER);
    if (chunk.type !== "key") return `${where}A key frame is required after configure() or flush().`;
    const codec = this._keyCodec;
    if (codec !== 0 && raw.videoKeyFrame(codec, input ?? chunk._bytes) === 0) {
      if (codec === H264 && this._annexB === null) {
        return `${where}A key frame is required after configure() or flush(). If you're using AVC formatted H.264 ` +
          "you must fill out the description field in the VideoDecoderConfig.";
      }
      return `${where}An EncodedVideoChunk was marked as type \`key\` but wasn't a key frame. A key frame is ` +
        "required after configure() or flush().";
    }
    return null;
  }

  _open(config: VideoDecoderConfig): boolean {
    const type = parseVideoCodec(config.codec);
    if (type === null || !supported(type)) return false;
    const [width, height] = this._hint(config);
    const codec = raw.videoDecoder(type.codec, width, height, config.optimizeForLatency === true ? 1 : 0);
    if (codec === null) return false;
    this._codec = codec;
    this._type = type;
    this._config = config;
    this._durations = new Map();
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
    this._durations = new Map();
  }

  _closeCodec(): void {
    this._codec = null;
  }

  _decodeChunk(chunk: EncodedVideoChunk, input: Uint8Array | null): boolean {
    const codec = this._codec;
    if (codec === null) return true;
    if (chunk.byteLength === 0) {
      this._shutdown(domException("EncodingError", "Null or empty decoder buffer."));
      return false;
    }
    this._durations.set(chunk.timestamp, chunk.duration);
    const generation = this._generation;
    const ok = raw.videoDecode(codec, input ?? chunk._bytes, chunk.timestamp) !== 0;
    this._deliver(codec, generation);
    if (!ok) {
      this._shutdown(domException("EncodingError", "Decoding error."));
      return false;
    }
    return true;
  }

  // Every picture the codec has made, as the frames `MakeOutput` hands on.
  _deliver(codec: MediaValue, generation: number): void {
    const meta = this._meta;
    for (;;) {
      const size = raw.videoNext(codec, meta);
      if (size === 0) break;
      const bytes = raw.videoTake(codec);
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
    // whole one; dav1d's take the bitstream's where that is; H.264's are
    // Chrome's reading of what FFmpeg would have put on the frame.
    let color: MediaColor;
    if (type.codec === AV1) color = gfxValid(bitstream) ? bitstream : configColor;
    else if (type.codec === H264) color = ffmpegColor(bitstream, configColor);
    else color = gfxValid(configColor) ? configColor : bitstream;
    const [nw, nh] = naturalSize(config, width, height, meta[16] ?? 0, meta[17] ?? 0);
    // `MakeOutput`: the duration of the chunk with this timestamp, and every
    // timestamp up to it dropped, frames coming out in presentation order,
    // which is not the order a stream with B-frames is decoded in.
    let duration: number | undefined = undefined;
    const seen = this._durations.get(timestamp);
    if (seen !== undefined) {
      if (seen !== null && seen !== 0) duration = seen;
      for (const ts of [...this._durations.keys()]) if (ts <= timestamp) this._durations.delete(ts);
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
