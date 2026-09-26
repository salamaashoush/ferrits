// A video codec string as Chrome's `ParseVideoCodecString` reads one, and a
// colour space as `media::VideoColorSpace` holds it: the four ITU-T H.273
// numbers, with the range as `gfx::ColorSpace::RangeID` has it.

import {
  VideoColorSpace,
  type VideoColorPrimaries,
  type VideoColorSpaceInit,
  type VideoMatrixCoefficients,
  type VideoTransferCharacteristics,
} from "./color_space.ts";

export const VP8 = 1;
export const VP9 = 2;
export const AV1 = 3;
export const H264 = 4;
export const HEVC = 5;
export const THEORA = 6;

// Ranges: nought is none, which no valid space has, and derived is what an
// HEVC codec string leaves to the bitstream.
export const RANGE_LIMITED = 1;
export const RANGE_FULL = 2;
const RANGE_DERIVED = 3;

export interface MediaColor {
  primaries: number;
  transfer: number;
  matrix: number;
  range: number;
}

// Chroma sampling as `media::VideoChromaSampling` has it, nought where the
// codec string says nothing.
export const SAMPLING_420 = 420;
export const SAMPLING_422 = 422;
export const SAMPLING_444 = 444;
export const SAMPLING_400 = 400;

export interface VideoType {
  codec: number;
  profile: number;
  bitDepth: number;
  color: MediaColor;
  subsampling: number;
  level: number;
}

const UNSPECIFIED = 2;

export function rec709(): MediaColor {
  return { primaries: 1, transfer: 1, matrix: 1, range: RANGE_LIMITED };
}

// `VideoColorSpace::GetPrimaryID` and its two siblings: the numbers H.273
// defines, and nought for one it does not.
function primaryId(v: number): number {
  return v < 1 || v > 22 || v === 3 || (v > 12 && v < 22) ? 0 : v;
}

function transferId(v: number): number {
  return v < 1 || v > 18 || v === 3 ? 0 : v;
}

function matrixId(v: number): number {
  return v < 0 || v > 11 || v === 3 || v === 10 ? -1 : v;
}

// Base's `StringToInt` of a field: decimal digits with an optional sign,
// nothing else, and inside an `int`.
function toInt(field: string): number | null {
  if (!/^[+-]?\d+$/.test(field)) return null;
  const v = Number(field);
  return v > 2147483647 || v < -2147483648 ? null : v;
}

function parseVp9(codec: string): VideoType | null {
  const fields = codec.split(".");
  if (fields.length < 4 || fields.length > 9 || fields[0] !== "vp09") return null;
  const values: number[] = [];
  for (let i = 1; i < fields.length; i++) {
    if (fields[i] === "") return null;
    const v = toInt(fields[i]!);
    if (v === null || v < 0) return null;
    values.push(v);
  }
  const profile = values[0]!;
  if (profile > 3) return null;
  const level = values[1]!;
  if (![10, 11, 20, 21, 30, 31, 40, 41, 50, 51, 52, 60, 61, 62].includes(level)) return null;
  const bitDepth = values[2]!;
  if (bitDepth !== 8 && bitDepth !== 10 && bitDepth !== 12) return null;
  const result: VideoType = {
    codec: VP9, profile, bitDepth, color: rec709(), subsampling: profile === 1 || profile === 3 ? SAMPLING_422 : SAMPLING_420,
    level,
  };
  if (values.length < 4) return result;
  const chroma = values[3]!;
  if (chroma > 3) return null;
  // Anything but 4:2:0 outside profiles 1 and 3 is read as 4:2:0.
  result.subsampling = chroma === 3 ? SAMPLING_444 : chroma === 2 ? SAMPLING_422 : SAMPLING_420;
  if (result.subsampling !== SAMPLING_420 && profile !== 1 && profile !== 3) result.subsampling = SAMPLING_420;
  if (values.length < 5) return result;
  const primaries = primaryId(values[4]!);
  if (primaries === 0) return null;
  if (values.length < 6) {
    result.color = { primaries, transfer: 1, matrix: 1, range: RANGE_LIMITED };
    return result;
  }
  const transfer = transferId(values[5]!);
  if (transfer === 0) return null;
  if (values.length < 7) {
    result.color = { primaries, transfer, matrix: 1, range: RANGE_LIMITED };
    return result;
  }
  const matrix = matrixId(values[6]!);
  if (matrix < 0) return null;
  if (values.length < 8) {
    result.color = { primaries, transfer, matrix, range: RANGE_LIMITED };
    return result;
  }
  if (values[7]! > 1) return null;
  result.color = { primaries, transfer, matrix, range: values[7] === 1 ? RANGE_FULL : RANGE_LIMITED };
  return result;
}

function parseAv1(codec: string): VideoType | null {
  const fields = codec.split(".");
  if (fields.length < 4 || fields.length > 10 || fields[0] !== "av01") return null;
  const tiered = fields[2]!;
  if (tiered.length !== 3 || (tiered[2] !== "M" && tiered[2] !== "H")) return null;
  fields[2] = tiered.substring(0, 2);
  const values: number[] = [0];
  for (let i = 1; i < fields.length; i++) {
    if (fields[i] === "") return null;
    const v = toInt(fields[i]!);
    if (v === null || v < 0) return null;
    values.push(v);
  }
  const profile = fields[1]!.length === 1 ? values[1]! : -1;
  if (profile < 0 || profile > 2) return null;
  if (values[2]! > 31) return null;
  const bitDepth = values[3]!;
  if (fields[3]!.length !== 2 || (bitDepth !== 8 && bitDepth !== 10 && bitDepth !== 12)) return null;
  const result: VideoType = {
    codec: AV1, profile, bitDepth, color: rec709(), subsampling: profile === 1 ? SAMPLING_444 : SAMPLING_420,
    level: values[2]!,
  };
  if (values.length <= 4) return result;
  const monochrome = values[4]!;
  if (fields[4]!.length !== 1 || monochrome > 1) return null;
  if (monochrome === 1 && profile === 1) return null;
  if (values.length <= 5) {
    if (monochrome === 1) result.subsampling = SAMPLING_400;
    return result;
  }
  const sub = fields[5]!;
  if (sub.length !== 3) return null;
  const sx = sub[0]!, sy = sub[1]!, pos = sub[2]!;
  if (sx < "0" || sx > "1" || sy < "0" || sy > "1" || pos < "0" || pos > "3") return null;
  if ((sx === "0" || sy === "0") && pos !== "0") return null;
  // A sampling the profile cannot carry leaves the profile's own.
  if (monochrome === 0 && sx === "0" && sy === "0" && profile !== 0) result.subsampling = SAMPLING_444;
  else if (monochrome === 0 && sx === "1" && sy === "0" && profile === 2) result.subsampling = SAMPLING_422;
  else if (monochrome === 0 && sx === "1" && sy === "1") result.subsampling = SAMPLING_420;
  else if (monochrome === 1 && sx === "1" && sy === "1") result.subsampling = SAMPLING_400;
  if (values.length <= 6) return result;
  const primaries = primaryId(values[6]!);
  if (fields[6]!.length !== 2 || primaries === 0) return null;
  if (values.length <= 7) {
    result.color = { primaries, transfer: 1, matrix: 1, range: RANGE_LIMITED };
    return result;
  }
  const transfer = transferId(values[7]!);
  if (fields[7]!.length !== 2 || transfer === 0) return null;
  if (values.length <= 8) {
    result.color = { primaries, transfer, matrix: 1, range: RANGE_LIMITED };
    return result;
  }
  const matrix = matrixId(values[8]!);
  if (fields[8]!.length !== 2 || matrix < 0) return null;
  if (values.length <= 9) {
    result.color = { primaries, transfer, matrix, range: RANGE_LIMITED };
    return result;
  }
  if (fields[9]!.length !== 1 || values[9]! > 1) return null;
  result.color = { primaries, transfer, matrix, range: values[9] === 1 ? RANGE_FULL : RANGE_LIMITED };
  return result;
}

// `TranslateLegacyAvc1CodecIds`: `avc1.66.30` and its two siblings, the
// profile and level in decimal, rewritten the way RFC 6381 spells them.
function legacyAvc(codec: string): string {
  const forms: [string, string][] = [["avc1.66.", "avc1.4200"], ["avc1.77.", "avc1.4D00"], ["avc1.100.", "avc1.6400"]];
  for (const [head, spelled] of forms) {
    if (!codec.startsWith(head)) continue;
    const level = codec.substring(head.length);
    if (!/^\d+$/.test(level)) return codec;
    const v = Number(level);
    if (v >= 256) return codec;
    return spelled + v.toString(16).toUpperCase().padStart(2, "0");
  }
  return codec;
}

const AVC_PROFILES = [66, 77, 83, 86, 88, 100, 110, 118, 122, 128, 244];
// The `profile_idc` of each of Chrome's H.264 `VideoCodecProfile`s, in
// that enum's order.
export const AVC_RANKS = [66, 77, 88, 100, 110, 122, 244, 83, 86, 128, 118];

function parseAvc(codec: string): VideoType | null {
  if (!codec.startsWith("avc1.") && !codec.startsWith("avc3.")) return null;
  const hex = codec.substring(5);
  if (codec.length !== 11 || !/^[0-9A-Fa-f]{6}$/.test(hex)) return null;
  const elem = parseInt(hex, 16);
  const constraints = (elem >> 8) & 0xff;
  const profile = (elem >> 16) & 0xff;
  if ((constraints & 3) !== 0) return null;
  if (!AVC_PROFILES.includes(profile)) return null;
  // A constraint flag names the simpler profile a stream also conforms to,
  // which is the one Chrome takes: `VideoCodecProfile`'s order, highest
  // first, through extended, main and baseline.
  let rank = AVC_RANKS.indexOf(profile);
  if ((constraints & 0x20) !== 0 && rank > 2) rank = 2;
  if ((constraints & 0x40) !== 0 && rank > 1) rank = 1;
  if ((constraints & 0x80) !== 0 && rank > 0) rank = 0;
  return { codec: H264, profile: AVC_RANKS[rank]!, bitDepth: 8, color: rec709(), subsampling: 0, level: elem & 0xff };
}

// Base's `HexStringToUInt` and `StringToUint`.
function hex(field: string): number | null {
  const digits = field.startsWith("0x") || field.startsWith("0X") ? field.substring(2) : field;
  if (!/^[0-9a-fA-F]+$/.test(digits)) return null;
  const v = parseInt(digits, 16);
  return v > 4294967295 ? null : v;
}

function unsigned(field: string): number | null {
  if (!/^\d+$/.test(field)) return null;
  const v = Number(field);
  return v > 4294967295 ? null : v;
}

// `ParseHEVCCodecId`: a profile from the idc or the compatibility flags, a
// tier and level, and up to six constraint bytes, with the range extension's
// bit depth and sampling read out of the first two.
function parseHevc(codec: string): VideoType | null {
  if (!codec.startsWith("hev1.") && !codec.startsWith("hvc1.")) return null;
  if (codec.length > 41) return null;
  const elem = codec.split(".").map((e) => e.trim());
  if (elem.length < 4 || elem.length > 10) return null;
  let profileField = elem[1]!;
  if (profileField.length > 0 && "ABC".includes(profileField[0]!)) profileField = profileField.substring(1);
  const idc = unsigned(profileField);
  if (idc === null || idc > 0x1f) return null;
  const flags = hex(elem[2]!);
  if (flags === null) return null;
  let profile = 0;
  const has = (value: number, bit: number): boolean => idc === value || (flags & bit) !== 0;
  if (has(11, 2048)) profile = 11;
  if (has(10, 1024)) profile = 10;
  if (has(9, 512)) profile = 9;
  if (has(8, 256)) profile = 8;
  if (has(7, 128)) profile = 7;
  if (has(6, 64)) profile = 6;
  if (has(5, 32)) profile = 5;
  if (has(4, 16)) profile = 4;
  if (has(2, 4)) profile = 2;
  if (has(1, 2)) profile = 1;
  if (has(3, 8)) profile = 3;
  if (profile === 0) return null;
  const tier = elem[3]!;
  if (tier.length === 0 || (tier[0] !== "L" && tier[0] !== "H")) return null;
  const level = unsigned(tier.substring(1));
  if (level === null || level > 0xff) return null;
  const constraints = [0, 0, 0, 0, 0, 0];
  for (let i = 4; i < elem.length; i++) {
    const byte = hex(elem[i]!);
    if (byte === null || byte > 0xff) return null;
    constraints[i - 4] = byte;
  }
  let bitDepth = 8;
  if (profile === 4) {
    const maxBits = (constraints[0]! >> 1) & 7;
    const max422 = (constraints[0]! & 1) !== 0, max420 = (constraints[1]! >> 7) !== 0;
    const mono = ((constraints[1]! >> 6) & 1) !== 0;
    if (maxBits === 0) bitDepth = 16;
    else if (maxBits === 4) bitDepth = 12;
    else if (maxBits === 6) bitDepth = 10;
    else if (maxBits === 7) bitDepth = 8;
    else return null;
    if (mono && (!max422 || !max420)) return null;
    if (max420 && !max422) return null;
  }
  return {
    codec: HEVC, profile, bitDepth, color: { primaries: 2, transfer: 2, matrix: 2, range: RANGE_DERIVED }, subsampling: 0,
    level,
  };
}

// `ParseVideoCodecString` with ambiguous matches refused, which is how
// WebCodecs asks: null for a string it does not know or cannot place.
export function parseVideoCodec(codec: string): VideoType | null {
  if (codec === "vp8" || codec === "vp8.0") {
    return { codec: VP8, profile: 0, bitDepth: 8, color: rec709(), subsampling: 0, level: 0 };
  }
  if (codec === "theora") return { codec: THEORA, profile: 0, bitDepth: 8, color: rec709(), subsampling: 0, level: 0 };
  return parseVp9(codec) ?? parseAv1(codec) ?? parseAvc(legacyAvc(codec)) ?? parseHevc(codec);
}

// `IsColorSpaceSupported`: every member H.273 defines, none left invalid.
function colorSupported(c: MediaColor): boolean {
  return c.primaries !== 0 && c.transfer !== 0 && c.matrix >= 0 && c.range !== 0;
}

// `IsDecoderSupportedVideoType` for the decoders this runtime has, which are
// the ones a page on Linux decodes with in software.
export function decoderSupported(type: VideoType): boolean {
  if (type.codec === VP8) return true;
  if (type.codec === VP9 || type.codec === AV1) return colorSupported(type.color);
  return false;
}

// `blink::VideoColorSpace::ToMediaColorSpace`: a member the program left
// out is unspecified, and a range left out is none at all.
export function mediaColorOf(init: VideoColorSpaceInit): MediaColor {
  const primaries: Record<string, number> = { bt709: 1, bt470bg: 5, smpte170m: 6, bt2020: 9, smpte432: 12 };
  const transfers: Record<string, number> = {
    bt709: 1, smpte170m: 6, "iec61966-2-1": 13, linear: 8, pq: 16, hlg: 18,
  };
  const matrices: Record<string, number> = { rgb: 0, bt709: 1, bt470bg: 5, smpte170m: 6, "bt2020-ncl": 9 };
  const p = init.primaries ?? null, t = init.transfer ?? null, m = init.matrix ?? null, f = init.fullRange ?? null;
  return {
    primaries: p === null ? UNSPECIFIED : primaries[p] ?? UNSPECIFIED,
    transfer: t === null ? UNSPECIFIED : transfers[t] ?? UNSPECIFIED,
    matrix: m === null ? UNSPECIFIED : matrices[m] ?? UNSPECIFIED,
    range: f === null ? 0 : f ? RANGE_FULL : RANGE_LIMITED,
  };
}

// Whether `gfx::ColorSpace` made of these numbers is valid: every member one
// it knows, none unspecified.
export function gfxValid(c: MediaColor): boolean {
  const p = primaryId(c.primaries), t = transferId(c.transfer), m = matrixId(c.matrix);
  return p !== 0 && p !== UNSPECIFIED && t !== 0 && t !== UNSPECIFIED && m >= 0 && m !== UNSPECIFIED &&
    (c.range === RANGE_LIMITED || c.range === RANGE_FULL);
}

// The `VideoColorSpace` a frame reports for these numbers: `gfx::ColorSpace`
// read back into the standard's enums, which name five primaries, six
// transfers and four matrices, the identity matrix not among them.
export function colorSpaceFromMedia(c: MediaColor): VideoColorSpace {
  const primaries: Record<number, VideoColorPrimaries> = {
    1: "bt709", 5: "bt470bg", 6: "smpte170m", 9: "bt2020", 12: "smpte432",
  };
  const transfers: Record<number, VideoTransferCharacteristics> = {
    1: "bt709", 6: "smpte170m", 13: "iec61966-2-1", 8: "linear", 16: "pq", 18: "hlg",
  };
  const matrices: Record<number, VideoMatrixCoefficients> = {
    1: "bt709", 5: "bt470bg", 6: "smpte170m", 9: "bt2020-ncl",
  };
  return new VideoColorSpace({
    primaries: primaries[c.primaries] ?? null,
    transfer: transfers[c.transfer] ?? null,
    matrix: matrices[c.matrix] ?? null,
    fullRange: c.range === RANGE_FULL ? true : c.range === RANGE_LIMITED ? false : null,
  });
}
