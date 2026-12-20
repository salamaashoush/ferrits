// `VideoEncoder`: `VideoFrame` in, `EncodedVideoChunk` out, over libvpx for
// VP8 and VP9, libaom for AV1 and OpenH264 for H.264, in
// `runtime/codec_video_encode.c`.
//
// Chrome's `EncoderBase` and its `VideoEncoder`: a request is worked the
// moment nothing blocks the queue, so an `encode` after the configuration took
// reaches the codec inside the call. A configure, a flush and a sixth encode
// in flight are what block, and each finishes in a task of its own, the way a
// codec offloaded to another thread reports back. A frame is converted and
// scaled to the configured size the way Chrome's software encoders do it, in
// `runtime/video_convert.c`.

import * as raw from "ferrits:webcodecs/raw";

import { domException } from "./buffers.ts";
import { EncodedVideoChunk } from "./chunk.ts";
import {
  type CodecState,
  type WebCodecsErrorCallback,
  abortError,
  closedError,
  prefix,
  report,
  unconfiguredError,
} from "./codec.ts";
import type { VideoColorSpace } from "./color_space.ts";
import { enforceRange, enumMember, nested } from "./idl.ts";
import type { HardwareAcceleration, VideoDecoderConfig } from "./video_decoder.ts";
import {
  H264,
  HEVC,
  type MediaColor,
  RANGE_FULL,
  RANGE_LIMITED,
  SAMPLING_420,
  SAMPLING_444,
  VP8,
  VP9,
  AV1,
  AVC_RANKS,
  type VideoType,
  colorSpaceFromMedia,
  parseVideoCodec,
} from "./video_codec.ts";
import {
  type AlphaOption,
  type Frame,
  FrameLayout,
  type VideoPixelFormat,
  VideoFrame,
  formatCode,
  isRGB,
  planeCount,
} from "./video_frame.ts";

export type VideoEncoderBitrateMode = "constant" | "variable" | "quantizer";
export type LatencyMode = "quality" | "realtime";
export type AvcBitstreamFormat = "annexb" | "avc";
export type HevcBitstreamFormat = "annexb" | "hevc";

export interface AvcEncoderConfig {
  format?: AvcBitstreamFormat;
}

export interface HevcEncoderConfig {
  format?: HevcBitstreamFormat;
}

export interface VideoEncoderConfig {
  codec: string;
  width: number;
  height: number;
  displayWidth?: number;
  displayHeight?: number;
  bitrate?: number;
  framerate?: number;
  hardwareAcceleration?: HardwareAcceleration;
  alpha?: AlphaOption;
  scalabilityMode?: string;
  bitrateMode?: VideoEncoderBitrateMode;
  latencyMode?: LatencyMode;
  contentHint?: string;
  avc?: AvcEncoderConfig;
  hevc?: HevcEncoderConfig;
}

export interface VideoEncoderEncodeOptionsForVp9 {
  quantizer?: number | null;
}

export interface VideoEncoderEncodeOptionsForAv1 {
  quantizer?: number | null;
}

export interface VideoEncoderEncodeOptionsForAvc {
  quantizer?: number | null;
}

export interface VideoEncoderEncodeOptionsForHevc {
  quantizer?: number | null;
}

export interface VideoEncoderEncodeOptions {
  keyFrame?: boolean;
  vp9?: VideoEncoderEncodeOptionsForVp9;
  av1?: VideoEncoderEncodeOptionsForAv1;
  avc?: VideoEncoderEncodeOptionsForAvc;
  hevc?: VideoEncoderEncodeOptionsForHevc;
}

export interface SvcOutputMetadata {
  temporalLayerId?: number;
}

export interface EncodedVideoChunkMetadata {
  decoderConfig?: VideoDecoderConfig;
  svc?: SvcOutputMetadata;
  alphaSideData?: ArrayBuffer | ArrayBufferView;
}

export type EncodedVideoChunkOutputCallback = (chunk: EncodedVideoChunk, metadata?: EncodedVideoChunkMetadata) => void;

export interface VideoEncoderInit {
  output: EncodedVideoChunkOutputCallback;
  error: WebCodecsErrorCallback;
}

export interface VideoEncoderSupport {
  supported: boolean;
  config: VideoEncoderConfig;
}

const OWNER = "VideoEncoder";
const DICT = "VideoEncoderConfig";
const ACCELERATIONS: HardwareAcceleration[] = ["no-preference", "prefer-hardware", "prefer-software"];
const ALPHAS: AlphaOption[] = ["keep", "discard"];
const MODES: VideoEncoderBitrateMode[] = ["constant", "variable", "quantizer"];
const LATENCIES: LatencyMode[] = ["quality", "realtime"];
const AVC_FORMATS: AvcBitstreamFormat[] = ["annexb", "avc"];
const HEVC_FORMATS: HevcBitstreamFormat[] = ["annexb", "hevc"];

// `media::limits`.
const MAX_DIMENSION = 32767;
const MAX_CANVAS = 536870911;
// `VideoEncodeAccelerator::kDefaultFramerate`.
const DEFAULT_FRAMERATE = 30;
// `ComputeMaxActiveEncodes` for an encoder that reports no frame delay.
const MAX_ACTIVE_ENCODES = 5;

// The numbers `runtime/codec_video_encode.c` reads, in its order.
const MODE_NONE = -1;
const MODE_VARIABLE = 0;
const MODE_CONSTANT = 1;
const MODE_QUANTIZER = 2;
const HINT_NONE = 0;
const HINT_SCREEN = 1;
const O_STATUS = 11;
const O_COUNT = 12;
const S_OK = 0;
const S_UNSUPPORTED_PROFILE = 1;
const S_UNSUPPORTED_CONFIG = 2;
const E_COUNT = 17;
const P_COUNT = 8;

const C_COUNT = 25;

// `gfx::ColorSpace::CreateREC601`, what an output whose colour space is not
// a whole one is described as, and `CreateREC709`, what an RGB frame whose
// colour space is not a whole one is converted into.
const REC601: MediaColor = { primaries: 6, transfer: 6, matrix: 6, range: RANGE_LIMITED };
const REC709: MediaColor = { primaries: 1, transfer: 1, matrix: 1, range: RANGE_LIMITED };

interface Parsed {
  config: VideoEncoderConfig;
  codec: string;
  width: number;
  height: number;
  // The message a `NotSupportedError` carries once the request is worked,
  // for a config parsed as far as the first thing Chrome does not support.
  notSupported: string | null;
  realtime: boolean;
  hint: number;
  mode: number;
  bitrate: number;
  display: [number, number] | null;
  framerate: number;
  layers: number;
  scalable: boolean;
  hw: HardwareAcceleration;
  type: VideoType | null;
}

function enforce(value: number | undefined, member: string, type: string, max: number, where: string): void {
  if (value !== undefined) enforceRange(value, member, DICT, type, 0, max, where);
}

// Web IDL's reading of the dictionary, member by member in code point order,
// before `ParseConfigStatic` looks at it.
function readConfig(config: VideoEncoderConfig, where: string): void {
  if (config.alpha !== undefined) enumMember(config.alpha, ALPHAS, "alpha", DICT, "AlphaOption", where);
  const avc = config.avc;
  if (avc !== undefined && avc.format !== undefined) {
    enumMember(avc.format, AVC_FORMATS, "format", "AvcEncoderConfig", "AvcBitstreamFormat", nested(where, "avc", DICT));
  }
  enforce(config.bitrate, "bitrate", "unsigned long long", 9007199254740991, where);
  if (config.bitrateMode !== undefined) {
    enumMember(config.bitrateMode, MODES, "bitrateMode", DICT, "VideoEncoderBitrateMode", where);
  }
  enforce(config.displayHeight, "displayHeight", "unsigned long", 4294967295, where);
  enforce(config.displayWidth, "displayWidth", "unsigned long", 4294967295, where);
  const framerate = config.framerate;
  if (framerate !== undefined && !Number.isFinite(framerate)) {
    throw new TypeError(`${where}Failed to read the 'framerate' property from '${DICT}': The provided double value is non-finite.`);
  }
  if (config.hardwareAcceleration !== undefined) {
    enumMember(config.hardwareAcceleration, ACCELERATIONS, "hardwareAcceleration", DICT, "HardwareAcceleration", where);
  }
  enforce(config.height, "height", "unsigned long", 4294967295, where);
  const hevc = config.hevc;
  if (hevc !== undefined && hevc.format !== undefined) {
    enumMember(hevc.format, HEVC_FORMATS, "format", "HevcEncoderConfig", "HevcBitstreamFormat", nested(where, "hevc", DICT));
  }
  if (config.latencyMode !== undefined) {
    enumMember(config.latencyMode, LATENCIES, "latencyMode", DICT, "LatencyMode", where);
  }
  enforce(config.width, "width", "unsigned long", 4294967295, where);
}

// printf's `%f`: six places, every digit of the integer part.
function fixed6(value: number): string {
  if (Math.abs(value) < 1e21) return value.toFixed(6);
  return `${BigInt(value)}.000000`;
}

// `ParseConfigStatic`: what `configure` and `isConfigSupported` throw a
// `TypeError` for, and what the request is refused for once it is worked.
function parse(config: VideoEncoderConfig, method: string): Parsed {
  const where = prefix(method, OWNER);
  if (config.codec.trim().length === 0) throw new TypeError(`${where}Invalid codec; codec is required.`);
  const width = Math.trunc(config.width), height = Math.trunc(config.height);
  if (height === 0 || width === 0) {
    throw new TypeError(`${where}Invalid size; height and width must be greater than zero.`);
  }
  const parsed: Parsed = {
    config, codec: config.codec, width, height, notSupported: null, realtime: false, hint: HINT_NONE,
    mode: MODE_NONE, bitrate: -1, display: null, framerate: DEFAULT_FRAMERATE, layers: 0, scalable: false,
    hw: config.hardwareAcceleration ?? "no-preference", type: null,
  };
  if (config.alpha === "keep") {
    parsed.notSupported = "Alpha encoding is not currently supported.";
    return parsed;
  }
  parsed.realtime = config.latencyMode === "realtime";
  if (config.contentHint === "detail" || config.contentHint === "text") parsed.hint = HINT_SCREEN;
  if (config.bitrateMode === "quantizer") {
    parsed.mode = MODE_QUANTIZER;
  } else if (config.bitrate !== undefined) {
    const bps = Math.min(Math.trunc(config.bitrate), 4294967295);
    if (bps === 0) throw new TypeError(`${where}Bitrate must be greater than zero.`);
    parsed.mode = config.bitrateMode === "constant" ? MODE_CONSTANT : MODE_VARIABLE;
    parsed.bitrate = bps;
  }
  const dw = config.displayWidth, dh = config.displayHeight;
  if (dw !== undefined && dh !== undefined) {
    if (Math.trunc(dh) === 0 || Math.trunc(dw) === 0) {
      throw new TypeError(`${where}Invalid display size; height and width must be greater than zero.`);
    }
    parsed.display = [Math.trunc(dw), Math.trunc(dh)];
  } else if (dw !== undefined || dh !== undefined) {
    throw new TypeError(`${where}Invalid display size; both height and width must be set together.`);
  }
  const framerate = config.framerate;
  if (framerate !== undefined) {
    if (framerate < 0.0001 || framerate > 1000000000) {
      parsed.notSupported = "Unsupported framerate; expected range from 0.000100 to 1000000000.000000, received " +
        `${fixed6(framerate)}.`;
      return parsed;
    }
    parsed.framerate = framerate;
  }
  const mode = config.scalabilityMode;
  if (mode !== undefined) {
    if (mode === "L1T1" || mode === "L1T2" || mode === "L1T3") {
      parsed.layers = mode === "L1T1" ? 1 : mode === "L1T2" ? 2 : 3;
      parsed.scalable = true;
    } else if (mode === "manual") {
      parsed.layers = -1;
    } else {
      parsed.notSupported = `Unsupported scalabilityMode: ${mode}`;
      return parsed;
    }
  }
  parsed.type = parseVideoCodec(config.codec);
  return parsed;
}

// `H264LevelToMaxFS`, table A-1.
function h264MaxFrameSize(level: number): number {
  const sizes: Record<number, number> = {
    9: 99, 10: 99, 11: 396, 12: 396, 13: 396, 20: 396, 21: 792, 22: 1620, 30: 1620, 31: 3600, 32: 5120,
    40: 8192, 41: 8192, 42: 8704, 50: 22080, 51: 36864, 52: 36864, 60: 139264, 61: 139264, 62: 139264,
  };
  return sizes[level] ?? 0;
}

// `VerifyCodecSupportStatic`: why the request is refused, or null.
function unsupported(p: Parsed): string | null {
  if (p.notSupported !== null) return p.notSupported;
  const w = p.width, h = p.height;
  if (h > MAX_DIMENSION) return `Invalid height; expected range from 1 to ${MAX_DIMENSION}, received ${h}.`;
  if (w > MAX_DIMENSION) return `Invalid width; expected range from 1 to ${MAX_DIMENSION}, received ${w}.`;
  if (w * h > MAX_CANVAS) {
    return `Invalid resolution; expected range from 1 to ${MAX_CANVAS}, received ${w * h} (${w} * ${h}).`;
  }
  const type = p.type;
  const codec = type === null ? 0 : type.codec;
  if (codec === AV1 || codec === VP8 || codec === VP9) return null;
  if (codec === HEVC) return [1, 2, 4].includes(type!.profile) ? null : "Unsupported hevc profile.";
  if (codec === H264 && type !== null) {
    if (w % 2 !== 0 || h % 2 !== 0) return "H264 only supports even sized frames.";
    const cw = Math.ceil(w / 16) * 16, ch = Math.ceil(h / 16) * 16;
    const maxArea = h264MaxFrameSize(type.level) * 256;
    if (cw * ch > maxArea) {
      const level = type.level;
      return `The provided resolution (${w}x${h}) has a coded area (${cw}*${ch}=${cw * ch}) which exceeds the ` +
        `maximum coded area (${maxArea}) supported by the AVC level (${(level / 10).toFixed(1)}) indicated by the ` +
        `codec string (0x${level.toString(16).toUpperCase().padStart(2, "0")}). You must either specify a lower ` +
        "resolution or higher AVC level.";
    }
    return null;
  }
  return "Unsupported codec type.";
}

// `CopyConfig`, whose members come out in code point order: every one the
// program gave, and the five with defaults whether it gave them or not.
// Chrome's IDL defaults `contentHint` to the empty string, which the
// standard's does not.
function copyConfig(config: VideoEncoderConfig): VideoEncoderConfig {
  const avc = config.avc, hevc = config.hevc;
  const bitrate = config.bitrate, framerate = config.framerate;
  const dw = config.displayWidth, dh = config.displayHeight;
  const hint = config.contentHint, mode = config.scalabilityMode;
  return {
    alpha: config.alpha ?? "discard",
    ...(avc !== undefined ? { avc: { format: avc.format ?? "avc" } } : {}),
    ...(bitrate !== undefined ? { bitrate: Math.trunc(bitrate) } : {}),
    bitrateMode: config.bitrateMode ?? "variable",
    codec: config.codec,
    contentHint: hint ?? "",
    ...(dh !== undefined ? { displayHeight: Math.trunc(dh) } : {}),
    ...(dw !== undefined ? { displayWidth: Math.trunc(dw) } : {}),
    ...(framerate !== undefined ? { framerate } : {}),
    hardwareAcceleration: config.hardwareAcceleration ?? "no-preference",
    height: Math.trunc(config.height),
    ...(hevc !== undefined ? { hevc: { format: hevc.format ?? "hevc" } } : {}),
    latencyMode: config.latencyMode ?? "quality",
    ...(mode !== undefined ? { scalabilityMode: mode } : {}),
    width: Math.trunc(config.width),
  };
}

// `CanReconfigure`: the same codec, profile, level and preference, so the
// encoder that exists takes the new options rather than being made again.
function sameEncoder(a: Parsed, b: Parsed): boolean {
  const ta = a.type, tb = b.type;
  const codecA = ta === null ? 0 : ta.codec, codecB = tb === null ? 0 : tb.codec;
  const profileA = ta === null ? -1 : ta.profile, profileB = tb === null ? -1 : tb.profile;
  const levelA = ta === null ? 0 : ta.level, levelB = tb === null ? 0 : tb.level;
  const avc = (p: Parsed): boolean => p.type?.codec === H264 && p.config.avc?.format === "annexb";
  const hevc = (p: Parsed): boolean => p.type?.codec === HEVC && p.config.hevc?.format === "annexb";
  return codecA === codecB && profileA === profileB && levelA === levelB && a.hw === b.hw && avc(a) === avc(b) &&
    hevc(a) === hevc(b);
}

// Why `VpxVideoEncoder::Initialize` refuses a profile's sampling or depth,
// as the message its status carries, or null.
function vpxRefusal(type: VideoType, p: Parsed): string | null {
  if (type.codec === VP8) return p.mode === MODE_QUANTIZER ? "VP8 doesn't support per-frame quantizer" : null;
  const profile = type.profile;
  if ((profile === 0 || profile === 2) && type.subsampling !== SAMPLING_420) {
    return "Only 4:2:0 subsampling is supported with VP9 profiles 0 and 2.";
  }
  if ((profile === 1 || profile === 3) && type.subsampling !== SAMPLING_444) {
    return "Only 4:4:4 subsampling is supported with VP9 profiles 1 and 3.";
  }
  if ((profile === 0 || profile === 1) && type.bitDepth !== 8) {
    return "Only 8-bit depth is supported with VP9 profiles 0 and 1.";
  }
  if ((profile === 2 || profile === 3) && type.bitDepth !== 10) {
    return "Only 10-bit depth is supported with VP9 profiles 2 and 3.";
  }
  return null;
}

// `media::GetProfileName` for H.264, by `AVC_RANKS`.
const AVC_NAMES = [
  "h264 baseline", "h264 main", "h264 extended", "h264 high", "h264 high 10", "h264 high 4:2:2",
  "h264 high 4:4:4 predictive", "h264 scalable baseline", "h264 scalable high", "h264 stereo high",
  "h264 multiview high",
];

// OpenH264's `MAX_MBS_PER_FRAME`, past which it fails a frame without saying.
const OPENH264_MAX_MBS = 36864;
// `H264LevelToMaxFS` for level 6.1, the most any H.264 frame may have.
const H264_MAX_FS = 139264;

function macroblocks(width: number, height: number): [number, number] {
  return [Math.floor((width + 15) / 16), Math.floor((height + 15) / 16)];
}

function tooLargeForOpenH264(width: number, height: number): boolean {
  const [w, h] = macroblocks(width, height);
  return w * h > OPENH264_MAX_MBS;
}

// The size checks `OpenH264VideoEncoder` makes on `Initialize` and on
// `ChangeOptions`, as the message its status carries.
function h264SizeRefusal(width: number, height: number): string | null {
  if (height < 16 || width < 16) return "Unsupported frame size which is less than 16";
  if (tooLargeForOpenH264(width, height)) return "Configured frame size exceeds OpenH264 max macroblocks";
  const [w, h] = macroblocks(width, height);
  if (w * h > H264_MAX_FS) return "Configured frame size exceeds H.264 level max macroblocks";
  const most = Math.sqrt(H264_MAX_FS * 8);
  if (w > most || h > most) return "Configured aspect ratio exceeds H.264 level limits";
  return null;
}

// `OpenH264VideoEncoder::Initialize`'s refusals, in its order.
function h264Refusal(type: VideoType, p: Parsed): string | null {
  if ((type.subsampling !== 0 && type.subsampling !== SAMPLING_420) || type.bitDepth !== 8) {
    return "Unsupported configuration parameters. (Unsupported subsampling or bit depth)";
  }
  const rank = AVC_RANKS.indexOf(type.profile);
  if (rank > 3) return `Unsupported codec profile. (Unsupported profile: ${AVC_NAMES[rank]})`;
  if (p.mode === MODE_QUANTIZER) return "Unsupported configuration parameters. (Unsupported bitrate mode)";
  const size = h264SizeRefusal(p.width, p.height);
  return size === null ? null : `Unsupported configuration parameters. (${size})`;
}

// What the software encoder's `Initialize` refuses a config for, as the
// error its done callback is run with, or null. libaom is built for eight
// bits and without the professional profile, as Chrome builds it.
function refusal(p: Parsed): string | null {
  const type = p.type!;
  if (type.codec === H264) return h264Refusal(type, p);
  if (type.codec !== AV1) {
    const why = vpxRefusal(type, p);
    return why === null ? null : `Unsupported configuration parameters. (${why})`;
  }
  let why: string | null = null;
  if (type.bitDepth !== 8) why = "Only 8-bit depth is supported for AV1 encoding.";
  else if (type.profile === 0 && type.subsampling !== SAMPLING_420) why = "Main profile only supports 4:2:0 subsampling.";
  else if (type.profile === 1 && type.subsampling !== SAMPLING_444) why = "High profile only supports 4:4:4 subsampling.";
  else if (type.profile === 2) return "Unsupported codec profile. (Professional profile is unsupported.)";
  return why === null ? null : `Unsupported configuration parameters. (${why})`;
}

function optionsOf(p: Parsed): Float64Array {
  const type = p.type!;
  const code = type.codec === VP8 ? 1 : type.codec === VP9 ? 2 : type.codec === AV1 ? 3 : 4;
  const annexb = type.codec === H264 && p.config.avc?.format === "annexb";
  return new Float64Array([
    code, type.codec === VP8 ? 0 : type.profile, p.width, p.height, p.bitrate, p.mode, p.framerate,
    p.realtime ? 1 : 0, p.hint, p.layers, annexb ? 1 : 0, 0,
  ]);
}

// Whether the codec has an encoder here: libvpx's two, libaom's and
// OpenH264's.
function hasSoftwareEncoder(p: Parsed): boolean {
  const type = p.type;
  return type !== null && (type.codec === VP8 || type.codec === VP9 || type.codec === AV1 || type.codec === H264);
}

// A codec made for a config, or the message its done callback is run with.
function openEncoder(p: Parsed): MediaValue | string {
  const why = refusal(p);
  if (why !== null) return why;
  const options = optionsOf(p);
  const codec = raw.videoEncoder(options);
  if (codec !== null) return codec;
  return statusMessage(options[O_STATUS] ?? 0);
}

function statusMessage(status: number): string {
  if (status === S_UNSUPPORTED_PROFILE) return "Unsupported codec profile.";
  if (status === S_UNSUPPORTED_CONFIG) return "Unsupported configuration parameters.";
  return "Encoder initialization error.";
}

const GFX_PRIMARIES: Record<string, number> = { bt709: 1, bt470bg: 5, smpte170m: 6, bt2020: 9, smpte432: 12 };
const GFX_TRANSFERS: Record<string, number> = {
  bt709: 1, smpte170m: 6, "iec61966-2-1": 13, linear: 8, pq: 16, hlg: 18,
};
const GFX_MATRICES: Record<string, number> = { rgb: 0, bt709: 1, bt470bg: 5, smpte170m: 6, "bt2020-ncl": 9 };

// `blink::VideoColorSpace::ToGfxColorSpace` in H.273 numbers: a member the
// space leaves out is invalid, nought, and an invalid matrix is -1 since
// nought is RGB.
function gfxColorOf(space: VideoColorSpace): MediaColor {
  const p = space.primaries, t = space.transfer, m = space.matrix, f = space.fullRange;
  return {
    primaries: p === null ? 0 : GFX_PRIMARIES[p] ?? 0,
    transfer: t === null ? 0 : GFX_TRANSFERS[t] ?? 0,
    matrix: m === null ? -1 : GFX_MATRICES[m] ?? -1,
    range: f === null ? 0 : f ? RANGE_FULL : RANGE_LIMITED,
  };
}

function gfxValid(c: MediaColor): boolean {
  return c.primaries !== 0 && c.transfer !== 0 && c.matrix !== -1 && c.range !== 0;
}

// `ToOpaqueMediaPixelFormat`: a planar frame with alpha is encoded as the
// same frame without its alpha plane.
function opaque(format: VideoPixelFormat): VideoPixelFormat {
  if (format === "I420A") return "I420";
  if (format === "I420AP10") return "I420P10";
  if (format === "I422A") return "I422";
  if (format === "I422AP10") return "I422P10";
  if (format === "I444A") return "I444";
  if (format === "I444AP10") return "I444P10";
  return format;
}

// `GetConversionFormat`: what a frame is converted to before the codec sees
// it, or null where the codec takes it as it is. AV1's main and high
// profiles ask what VP9's 0 and 1 do.
function conversionFormat(type: VideoType, format: VideoPixelFormat, copy: boolean): VideoPixelFormat | null {
  const profile = type.codec === VP8 ? 0 : type.profile;
  if (profile === 0) return (format !== "NV12" && format !== "I420") || copy ? "I420" : null;
  if (profile === 1) return format !== "I444" || copy ? "I444" : null;
  if (profile === 2) return format !== "I420P10" || copy ? "I420P10" : null;
  return format !== "I444P10" || copy ? "I444P10" : null;
}

// `VideoFrameConverter::GetDestinationColorSpace`: a YUV frame's own, and
// for RGB the same primaries, transfer and range under the YUV matrix they
// imply, BT.709 limited where the frame's is not a whole one.
function destinationColor(format: VideoPixelFormat, color: MediaColor): MediaColor {
  if (!isRGB(format)) return color;
  if (!gfxValid(color)) return REC709;
  const { primaries, transfer } = color;
  const matrix = transfer === 16 || transfer === 18 || primaries === 9 ? 9
    : primaries === 6 || primaries === 4 || primaries === 5 ? 6 : 1;
  return { primaries, transfer, matrix, range: color.range };
}

// The planes the codec reads for one frame, their size, and the colour space
// they are in.
interface Input {
  bytes: Uint8Array;
  format: VideoPixelFormat;
  offsets: number[];
  strides: number[];
  width: number;
  height: number;
  color: MediaColor;
}

// Planes of one format and size in memory the encoder owns.
interface Planes {
  format: VideoPixelFormat;
  width: number;
  height: number;
  layout: FrameLayout;
  bytes: Uint8Array;
}

function planesFor(held: Planes | null, format: VideoPixelFormat, width: number, height: number): Planes {
  if (held !== null && held.format === format && held.width === width && held.height === height) return held;
  const layout = new FrameLayout(format, width, height, undefined, "");
  return { format, width, height, layout, bytes: new Uint8Array(layout.size()) };
}

// What every encode reuses rather than allocates: the codec has read the
// planes before `encode` returns, so a converted frame's memory is free for the next
// one, as Chrome's frame pool makes it.
class Scratch {
  readonly params = new Float64Array(C_COUNT);
  readonly meta = new Float64Array(E_COUNT);
  readonly packet = new Float64Array(P_COUNT);
  readonly input: Input = {
    bytes: new Uint8Array(0), format: "I420", offsets: [0, 0, 0], strides: [0, 0, 0], width: 0, height: 0,
    color: REC601,
  };
  converted: Planes | null = null;
  space: VideoColorSpace | null = null;
  color: MediaColor = REC601;

  colorOf(space: VideoColorSpace): MediaColor {
    if (space !== this.space) {
      this.space = space;
      this.color = gfxColorOf(space);
    }
    return this.color;
  }

  // The destination half of the conversion parameters, and the planes the
  // input reads from then on.
  into(planes: Planes): void {
    const p = this.params, input = this.input, layout = planes.layout;
    p[11] = formatCode(planes.format);
    p[12] = planes.width;
    p[13] = planes.height;
    for (let i = 0; i < 3; i++) {
      p[14 + i] = layout.offsets[i] ?? 0;
      p[18 + i] = layout.strides[i] ?? 0;
    }
    input.bytes = planes.bytes;
    input.format = planes.format;
    input.width = planes.width;
    input.height = planes.height;
    for (let i = 0; i < 3; i++) {
      input.offsets[i] = layout.offsets[i] ?? 0;
      input.strides[i] = layout.strides[i] ?? 0;
    }
  }
}

// `NeedsManualResizing`: OpenH264 scales a frame down itself, as long as
// it keeps its shape and is not too large for it.
function needsManualResizing(width: number, height: number, toWidth: number, toHeight: number): boolean {
  if (width <= 0 || height <= 0 || toWidth <= 0 || toHeight <= 0) return true;
  if (tooLargeForOpenH264(width, height)) return true;
  if (toWidth > width || toHeight > height) return true;
  return width / height !== toWidth / toHeight;
}

// The software encoders' preparation of a frame: converted and scaled
// where it must be, in the colour space the conversion decides.
function inputOf(f: Frame, type: VideoType, width: number, height: number, scratch: Scratch): Input | null {
  const format = opaque(f.format);
  const visible = f.visible;
  const planar = !isRGB(format) && format !== "NV12";
  let target: VideoPixelFormat | null;
  if (type.codec === H264) {
    const copy = format !== "I420" || needsManualResizing(visible.width, visible.height, width, height) ||
      f.strides[1] !== f.strides[2];
    target = copy ? "I420" : null;
  } else {
    const copy = visible.width !== width || visible.height !== height || (planar && f.strides[1] !== f.strides[2]);
    target = conversionFormat(type, format, copy);
  }
  const input = scratch.input;
  input.bytes = f.bytes;
  input.format = format;
  input.width = visible.width;
  input.height = visible.height;
  input.color = scratch.colorOf(f.colorSpace);
  const planes = planeCount(format);
  for (let i = 0; i < 3; i++) {
    input.offsets[i] = i < planes ? f.at(i, visible) : 0;
    input.strides[i] = i < planes ? f.strides[i] ?? 0 : 0;
  }
  if (target === null) return input;
  const p = scratch.params;
  p[0] = formatCode(format);
  p[1] = visible.width;
  p[2] = visible.height;
  for (let i = 0; i < 4; i++) {
    p[3 + i] = i < planes ? f.at(i, visible) : 0;
    p[7 + i] = i < planes ? f.strides[i] ?? 0 : 0;
  }
  p[22] = visible.x === 0 && visible.y === 0 && visible.width === width && visible.height === height ? 1 : 0;
  const color = destinationColor(format, input.color);
  p[23] = color.matrix;
  p[24] = color.range === RANGE_FULL ? 1 : 0;
  const converted = planesFor(scratch.converted, target, width, height);
  scratch.converted = converted;
  scratch.into(converted);
  if (raw.convertScale(f.bytes, p, converted.bytes) === 0) return null;
  input.color = color;
  return input;
}

// Web IDL's `unsigned short`, which takes any number modulo 2^16.
function unsignedShort(value: number): number {
  if (!Number.isFinite(value)) return 0;
  const n = Math.trunc(value) % 65536;
  return n < 0 ? n + 65536 : n;
}

// `CreateEncodeOptions`: a per-frame quantizer is read only for the codec
// configured and only in quantizer mode.
function quantizerOf(options: VideoEncoderEncodeOptions, p: Parsed): number {
  if (p.mode !== MODE_QUANTIZER || p.type === null) return -1;
  const codec = p.type.codec;
  const q = codec === VP9 ? options.vp9?.quantizer : codec === AV1 ? options.av1?.quantizer
    : codec === H264 ? options.avc?.quantizer : codec === HEVC ? options.hevc?.quantizer : undefined;
  return q === undefined || q === null ? -1 : unsignedShort(q);
}

const CONFIGURE = 0;
const RECONFIGURE = 1;
const ENCODE = 2;
const FLUSH = 3;

interface Request {
  type: number;
  resetCount: number;
  parsed: Parsed | null;
  frame: VideoFrame | null;
  options: VideoEncoderEncodeOptions;
  resolve: (() => void) | null;
  reject: ((error: DOMException) => void) | null;
}

function request(type: number, resetCount: number): Request {
  return { type, resetCount, parsed: null, frame: null, options: {}, resolve: null, reject: null };
}

// What one encode made, handed back in a task of its own, with the decoder
// description it came with where the parameter sets changed.
interface Output {
  bytes: Uint8Array;
  description: Uint8Array | null;
  key: boolean;
  temporal: number;
  timestamp: number;
  color: MediaColor;
}

// What the decoder config of an output is made of, which a new one is
// emitted for whenever it changes.
function decoderKey(p: Parsed, color: MediaColor, rotation: number, flip: boolean,
    description: Uint8Array | null): string {
  const d = p.display;
  return `${p.codec}|${p.type?.profile}|${p.width}x${p.height}|${d === null ? "" : `${d[0]}x${d[1]}`}|` +
    `${color.primaries},${color.transfer},${color.matrix},${color.range}|${rotation}|${flip}|` +
    (description === null ? "" : description.join(","));
}

const NO_DESCRIPTION = new Uint8Array(0);

export class VideoEncoder extends EventTarget {
  _state: CodecState = "unconfigured";
  _output: EncodedVideoChunkOutputCallback | null;
  _error: WebCodecsErrorCallback | null;
  _requests: Request[] = [];
  _blocking: Request | null = null;
  _requested = 0;
  _activeEncodes = 0;
  _resetCount = 0;
  _active: Parsed | null = null;
  _codec: MediaValue | null = null;
  _lastDecoder: string | null = null;
  // The last decoder description, which an output that brings none of its
  // own is described by, as `last_decoder_config_`'s extra data is.
  _lastDescription: Uint8Array | null = null;
  // The first frame's turn since the last `configure`, which every frame
  // after must share.
  _transform: [number, boolean] | null = null;
  // Each frame's duration and turn by its timestamp, which the chunk made
  // of it takes.
  _frames: Map<number, [number | null, number, boolean]> = new Map();
  _scratch = new Scratch();
  _dequeueOwed = false;
  _ondequeue: ((event: Event) => void) | null = null;
  _ondequeueListening = false;

  constructor(init: VideoEncoderInit) {
    super();
    this._output = init.output;
    this._error = init.error;
  }

  get state(): CodecState { return this._state; }
  get encodeQueueSize(): number { return this._requested; }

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

  configure(config: VideoEncoderConfig): void {
    readConfig(config, prefix("configure", OWNER));
    if (this._state === "closed") throw closedError("configure", "configure", OWNER);
    this._transform = null;
    const parsed = parse(config, "configure");
    const r = request(CONFIGURE, this._resetCount);
    const active = this._active;
    if (active !== null && this._state === "configured" && sameEncoder(active, parsed)) {
      r.type = RECONFIGURE;
    } else {
      this._state = "configured";
    }
    r.parsed = parsed;
    this._enqueue(r);
  }

  encode(frame: VideoFrame, options: VideoEncoderEncodeOptions = {}): void {
    if (this._state === "closed") throw closedError("encode", "encode", OWNER);
    if (this._state === "unconfigured") throw unconfiguredError("encode", OWNER);
    const where = prefix("encode", OWNER);
    const f = frame._frame;
    if (f !== null) {
      const transform = this._transform;
      if (transform === null) {
        this._transform = [f.rotation, f.flip];
      } else if (transform[0] !== f.rotation || transform[1] !== f.flip) {
        throw domException("DataError", `${where}Encoding frames with different orientations is not allowed. ` +
          "You must either reorient the frames or reconfigure the encoder.");
      }
    }
    if (f === null) throw new TypeError(`${where}Cannot encode closed input.`);
    const r = request(ENCODE, this._resetCount);
    r.frame = frame.clone();
    r.options = options;
    this._requested++;
    this._enqueue(r);
  }

  flush(): Promise<void> {
    if (this._state === "closed") return Promise.reject(closedError("flush", "flush", OWNER));
    if (this._state === "unconfigured") return Promise.reject(unconfiguredError("flush", OWNER));
    const r = request(FLUSH, this._resetCount);
    const done = new Promise<void>((resolve, reject) => {
      r.resolve = resolve;
      r.reject = reject;
    });
    this._enqueue(r);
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

  static isConfigSupported(config: VideoEncoderConfig): Promise<VideoEncoderSupport> {
    let parsed: Parsed;
    try {
      readConfig(config, prefix("isConfigSupported", OWNER));
      parsed = parse(config, "isConfigSupported");
    } catch (e) {
      return Promise.reject(e);
    }
    const copy = copyConfig(config);
    if (unsupported(parsed) !== null) return Promise.resolve({ supported: false, config: copy });
    // No encoder here is a platform one, so only a software encoder can say
    // yes, and only where the program did not require hardware.
    let supported = false;
    if (parsed.hw !== "prefer-hardware" && hasSoftwareEncoder(parsed)) {
      supported = typeof openEncoder(parsed) !== "string";
    }
    return Promise.resolve({ supported, config: copy });
  }

  _enqueue(r: Request): void {
    this._requests.push(r);
    this._process();
  }

  // `ProcessRequests`.
  _process(): void {
    while (this._requests.length > 0 && this._blocking === null && this._activeEncodes < MAX_ACTIVE_ENCODES) {
      const r = this._requests.shift()!;
      if (r.type === CONFIGURE) this._processConfigure(r);
      else if (r.type === RECONFIGURE) this._processReconfigure(r);
      else if (r.type === ENCODE) this._processEncode(r);
      else this._processFlush(r);
    }
  }

  _queueHandleError(error: DOMException): void {
    setImmediate(() => this._handleError(error));
  }

  _processConfigure(r: Request): void {
    this._blocking = r;
    const parsed = r.parsed!;
    this._active = parsed;
    const why = unsupported(parsed);
    if (why !== null) {
      this._queueHandleError(domException("NotSupportedError", why));
      return;
    }
    // An encoder that exists is flushed first, which is a task; the GPU's
    // answer on whether it encodes is already known by then, so asking it
    // is not.
    if (this._codec !== null) {
      setImmediate(() => {
        if (this._resetCount !== r.resetCount) return;
        this._continueConfigure(r);
      });
      return;
    }
    this._continueConfigure(r);
  }

  // `ContinueConfigureWithGpuFactories`: no encoder here is a platform one,
  // so a program requiring hardware, or a codec with no software encoder,
  // is refused at once, and the software encoder's own answer is a task.
  _continueConfigure(r: Request): void {
    const parsed = r.parsed!;
    this._codec = null;
    if (parsed.hw === "prefer-hardware" || !hasSoftwareEncoder(parsed)) {
      this._queueHandleError(domException("OperationError", "Encoder creation error."));
      return;
    }
    this._lastDecoder = null;
    this._lastDescription = null;
    const made = openEncoder(parsed);
    if (typeof made !== "string") this._codec = made;
    setImmediate(() => {
      if (this._resetCount !== r.resetCount) return;
      if (typeof made === "string") {
        this._handleError(domException("OperationError", made));
        return;
      }
      this._blocking = null;
      this._process();
    });
  }

  _processReconfigure(r: Request): void {
    const parsed = r.parsed!;
    const why = unsupported(parsed);
    if (why !== null) {
      this._queueHandleError(domException("NotSupportedError", why));
      return;
    }
    this._blocking = r;
    setImmediate(() => {
      if (this._resetCount !== r.resetCount) return;
      this._active = parsed;
      const codec = this._codec;
      let ok = false;
      if (codec !== null && refusal(parsed) === null) {
        const options = optionsOf(parsed);
        ok = raw.videoEncoderChange(codec, options) !== 0 && (options[O_STATUS] ?? 0) === S_OK;
      }
      setImmediate(() => {
        if (this._resetCount !== r.resetCount) return;
        if (ok) {
          this._blocking = null;
          this._process();
          return;
        }
        // The encoder that exists would not take the change, so it is made
        // again from the whole configuration.
        r.type = CONFIGURE;
        this._processConfigure(r);
      });
    });
  }

  _processEncode(r: Request): void {
    const frame = r.frame!;
    const active = this._active;
    const codec = this._codec;
    this._activeEncodes++;
    this._requested--;
    this._scheduleDequeue();
    const resetCount = this._resetCount;
    const f = frame._frame;
    let outputs: Output[] | null = [];
    if (f !== null && active !== null && codec !== null && active.type !== null) {
      this._frames.set(frame.timestamp, [frame.duration, f.rotation, f.flip]);
      const input = inputOf(f, active.type, active.width, active.height, this._scratch);
      outputs = input === null ? null : this._encodeInput(codec, active, input, frame.timestamp, r.options);
    }
    frame.close();
    const failed = outputs === null;
    setImmediate(() => {
      if (this._resetCount !== resetCount) return;
      if (outputs !== null) for (const out of outputs) this._deliver(active!, out);
      this._activeEncodes--;
      if (failed) {
        this._handleError(domException("OperationError", "Encoding error."));
        return;
      }
      this._process();
    });
  }

  _encodeInput(codec: MediaValue, active: Parsed, input: Input, timestamp: number,
      options: VideoEncoderEncodeOptions): Output[] | null {
    const meta = this._scratch.meta;
    meta[0] = formatCode(input.format);
    for (let i = 0; i < 3; i++) {
      meta[1 + i] = input.offsets[i]!;
      meta[4 + i] = input.strides[i]!;
    }
    meta[7] = options.keyFrame === true ? 1 : 0;
    meta[8] = quantizerOf(options, active);
    meta[9] = Math.trunc((1 / active.framerate) * 1000000);
    meta[10] = timestamp;
    meta[11] = input.color.primaries;
    meta[12] = input.color.transfer;
    meta[13] = input.color.matrix;
    meta[14] = input.color.range;
    meta[15] = input.width;
    meta[16] = input.height;
    if (raw.videoEncode(codec, input.bytes, meta) === 0) return null;
    const outputs: Output[] = [];
    const packet = this._scratch.packet;
    for (;;) {
      const size = raw.videoEncodedNext(codec, packet);
      if (size === 0) break;
      const bytes = new Uint8Array(size);
      const described = packet[7] ?? 0;
      const description = described > 0 ? new Uint8Array(described) : null;
      raw.videoEncodedTake(codec, bytes, description ?? NO_DESCRIPTION);
      outputs.push({
        bytes, description, key: packet[0] !== 0, temporal: packet[1] ?? 0, timestamp: packet[2] ?? 0,
        color: input.color,
      });
    }
    return outputs;
  }

  // `CallOutputCallback`: the chunk, and the decoder config whenever what
  // it would say changed since the last one.
  _deliver(active: Parsed, out: Output): void {
    if (this._state !== "configured" || this._output === null) return;
    const seen = this._frames.get(out.timestamp);
    let duration: number | null = null;
    let rotation = 0, flip = false;
    if (seen !== undefined) {
      duration = seen[0];
      rotation = seen[1];
      flip = seen[2];
      this._forgetBefore(out.timestamp);
    }
    const chunk = new EncodedVideoChunk({
      type: out.key ? "key" : "delta", timestamp: out.timestamp,
      duration: duration ?? undefined, data: out.bytes,
      transfer: [out.bytes.buffer],
    });
    const metadata: EncodedVideoChunkMetadata = {};
    const color = gfxValid(out.color) ? out.color : REC601;
    const description = out.description ?? this._lastDescription;
    const key = decoderKey(active, color, rotation, flip, description);
    if (this._lastDecoder !== key) {
      const decoderConfig: VideoDecoderConfig = {
        codec: active.codec,
        codedHeight: active.height,
        codedWidth: active.width,
        colorSpace: colorSpaceFromMedia(color).toJSON(),
      };
      if (description !== null && description.length > 0) decoderConfig.description = description.slice().buffer;
      const display = active.display;
      if (display !== null) {
        decoderConfig.displayAspectHeight = display[1];
        decoderConfig.displayAspectWidth = display[0];
      }
      decoderConfig.flip = flip;
      decoderConfig.hardwareAcceleration = "no-preference";
      decoderConfig.rotation = rotation;
      metadata.decoderConfig = decoderConfig;
      this._lastDecoder = key;
      this._lastDescription = description;
    }
    if (active.scalable) metadata.svc = { temporalLayerId: out.temporal };
    const callback = this._output;
    try {
      callback(chunk, metadata);
    } catch (e) {
      report(e);
    }
  }

  // Outputs may come out of order, by no more than sixteen, so what is
  // older than that is let go of, as `frame_metadata_` is.
  _forgetBefore(timestamp: number): void {
    let older = 0;
    for (const t of this._frames.keys()) if (t < timestamp) older++;
    if (older <= 16) return;
    const gone: number[] = [];
    for (const t of this._frames.keys()) if (t <= timestamp) gone.push(t);
    for (const t of gone) this._frames.delete(t);
  }

  _processFlush(r: Request): void {
    this._blocking = r;
    setImmediate(() => {
      if (this._resetCount !== r.resetCount) return;
      if (r.resolve !== null) r.resolve();
      r.resolve = null;
      r.reject = null;
      this._blocking = null;
      this._process();
    });
  }

  _scheduleDequeue(): void {
    if (this._dequeueOwed) return;
    this._dequeueOwed = true;
    setImmediate(() => {
      this._dequeueOwed = false;
      this.dispatchEvent(new Event("dequeue"));
    });
  }

  // `ResetInternal`: the request in progress and every one waiting is
  // rejected or dropped, the queue size goes to zero, and the codec goes.
  _resetInternal(error: DOMException): void {
    this._resetCount++;
    const blocking = this._blocking;
    if (blocking !== null && blocking.reject !== null) {
      blocking.reject(error);
      blocking.resolve = null;
      blocking.reject = null;
    }
    const passed = this._requests;
    this._requests = [];
    for (const r of passed) {
      if (r.reject !== null) r.reject(error);
      if (r.frame !== null) r.frame.close();
    }
    if (this._requested > 0) {
      this._requested = 0;
      this._scheduleDequeue();
    }
    this._blocking = null;
    this._activeEncodes = 0;
    this._lastDecoder = null;
    this._lastDescription = null;
    this._codec = null;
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
