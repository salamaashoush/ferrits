// `VideoFrame`: pixels in one of the formats the standard lists, the
// rectangle of them a program sees, the size they are shown at and how they
// are turned.
//
// Chrome's model, whose edges a program sees: the pixels are a frame shared
// by every `VideoFrame` cloned or wrapped from it, and a `VideoFrame` is a
// handle on one that `close` lets go of. A frame made from bytes copies the
// visible rectangle into one of its own, at a coded size rounded up to the
// format's sampling, unless the program transferred the bytes, and then it
// wraps them where they are. A copy to an RGB format is libyuv's conversion
// into Skia's native order and Skia's draw into the destination's, rounding
// for rounding, in `runtime/video_frame.c`.

import * as raw from "tsllvm:webcodecs/raw";
import * as canvasRaw from "tsllvm:canvas/raw";
import { ImageBitmap, OffscreenCanvas, _copySkiaImageToTexture } from "tsllvm:canvas";
import type { GPUQueue, GPUExternalImageCopy } from "tsllvm:webgpu";
import { DOMRectReadOnly, type DOMRectInit } from "tsllvm:geometry";
import { type AllowSharedBufferSource, bytesOf, domException } from "./buffers.ts";
import { VideoColorSpace, colorSpaceOf, type VideoColorSpaceInit } from "./color_space.ts";
import { enforceRange, enumMember, finiteDouble, nested } from "./idl.ts";

export type VideoPixelFormat =
  | "I420" | "I420P10" | "I420P12" | "I420A" | "I420AP10" | "I420AP12"
  | "I422" | "I422P10" | "I422P12" | "I422A" | "I422AP10" | "I422AP12"
  | "I444" | "I444P10" | "I444P12" | "I444A" | "I444AP10" | "I444AP12"
  | "NV12" | "RGBA" | "RGBX" | "BGRA" | "BGRX";

export type AlphaOption = "keep" | "discard";
export type PredefinedColorSpace = "srgb" | "srgb-linear" | "display-p3" | "display-p3-linear";

export interface PlaneLayout {
  offset: number;
  stride: number;
}

// The registry the standard points at has members behind flags in Chrome
// and none a page reads by default, so what `metadata()` answers is empty.
export interface VideoFrameMetadata {}

export interface VideoFrameInit {
  duration?: number;
  timestamp?: number;
  alpha?: AlphaOption;
  visibleRect?: DOMRectInit;
  rotation?: number;
  flip?: boolean;
  displayWidth?: number;
  displayHeight?: number;
  metadata?: VideoFrameMetadata;
}

export interface VideoFrameBufferInit {
  format: VideoPixelFormat;
  codedWidth: number;
  codedHeight: number;
  timestamp: number;
  duration?: number;
  layout?: PlaneLayout[];
  visibleRect?: DOMRectInit;
  rotation?: number;
  flip?: boolean;
  displayWidth?: number;
  displayHeight?: number;
  colorSpace?: VideoColorSpaceInit;
  transfer?: ArrayBuffer[];
  metadata?: VideoFrameMetadata;
}

export interface VideoFrameCopyToOptions {
  rect?: DOMRectInit;
  layout?: PlaneLayout[];
  format?: VideoPixelFormat;
  colorSpace?: PredefinedColorSpace;
}

// The enum's order, which is also the number a format is to the runtime.
export const FORMATS: VideoPixelFormat[] = [
  "I420", "I420P10", "I420P12", "I420A", "I420AP10", "I420AP12",
  "I422", "I422P10", "I422P12", "I422A", "I422AP10", "I422AP12",
  "I444", "I444P10", "I444P12", "I444A", "I444AP10", "I444AP12",
  "NV12", "RGBA", "RGBX", "BGRA", "BGRX",
];

// Chrome 152's own list is the standard's without the three 12-bit formats
// with alpha, so a page names one of those and is told it is no format at all.
const CHROME_FORMATS: VideoPixelFormat[] = FORMATS.filter((f) => !f.endsWith("AP12"));

// `media::limits`.
const MAX_DIMENSION = 32767;
const MAX_CANVAS = 536870911;

export function formatCode(format: VideoPixelFormat): number { return FORMATS.indexOf(format); }

export function isRGB(format: VideoPixelFormat): boolean {
  return format === "RGBA" || format === "RGBX" || format === "BGRA" || format === "BGRX";
}

function isOpaque(format: VideoPixelFormat): boolean {
  return format === "RGBX" || format === "BGRX" || (!isRGB(format) && !format.includes("A"));
}

// The format with its alpha plane or channel dropped, which is what
// `alpha: "discard"` wraps a frame as.
function opaqueOf(format: VideoPixelFormat): VideoPixelFormat {
  if (format === "RGBA") return "RGBX";
  if (format === "BGRA") return "BGRX";
  if (isRGB(format) || format === "NV12") return format;
  return format.replace("A", "") as VideoPixelFormat;
}

export function planeCount(format: VideoPixelFormat): number {
  if (isRGB(format)) return 1;
  if (format === "NV12") return 2;
  return format.includes("A") ? 4 : 3;
}

// `VideoFrame::SampleSize`: how many pixels one sample of a plane covers.
export function sampleWidth(format: VideoPixelFormat, plane: number): number {
  if (plane === 0 || plane === 3 || isRGB(format) || format.startsWith("I444")) return 1;
  return 2;
}

export function sampleHeight(format: VideoPixelFormat, plane: number): number {
  if (plane === 0 || plane === 3 || isRGB(format) || !(format.startsWith("I420") || format === "NV12")) return 1;
  return 2;
}

// `VideoFrame::BytesPerElement`.
export function bytesPerElement(format: VideoPixelFormat, plane: number): number {
  if (isRGB(format)) return 4;
  if (format === "NV12") return plane === 0 ? 1 : 2;
  return format.includes("P1") ? 2 : 1;
}

export function bitDepth(format: VideoPixelFormat): number {
  if (format.includes("P10")) return 10;
  if (format.includes("P12")) return 12;
  return 8;
}

// `VideoFrame::CommonAlignment`: the sampling every plane agrees on.
function alignmentWidth(format: VideoPixelFormat): number {
  return format.startsWith("I444") || isRGB(format) ? 1 : 2;
}

function alignmentHeight(format: VideoPixelFormat): number {
  return format.startsWith("I420") || format === "NV12" ? 2 : 1;
}

function planeSize(frameSize: number, sampleSize: number): number {
  return Math.trunc((frameSize + sampleSize - 1) / sampleSize);
}

// A rectangle in whole pixels, which is what a `gfx::Rect` is.
export interface Rect { x: number; y: number; width: number; height: number; }

const U32 = 4294967295;
const I53 = 9007199254740991;

const TWO_64 = 18446744073709551616;

// Web IDL's `unsigned long long` and `long long` with no `[EnforceRange]`:
// truncated, taken modulo 2^64, and the upper half read as negative for the
// signed one. NaN and the infinities are zero.
function unsignedLongLong(value: number): number {
  if (!Number.isFinite(value)) return 0;
  const n = Math.trunc(value) % TWO_64;
  return n < 0 ? n + TWO_64 : n;
}

function longLong(value: number): number {
  const n = unsignedLongLong(value);
  return n >= TWO_64 / 2 ? n - TWO_64 : n;
}

// `ToInt31` then `ToGfxRect`: a rectangle of whole pixels inside the coded
// size, refused by the first of its members that is not.
export function toRect(init: DOMRectInit, name: string, codedWidth: number, codedHeight: number,
    prefix: string): Rect {
  const int31 = (value: number, member: string): number => {
    if (!Number.isFinite(value)) throw new TypeError(`${prefix}Invalid ${name}. ${member} must be finite.`);
    const v = Math.trunc(value);
    if (v < 0) throw new TypeError(`${prefix}Invalid ${name}. ${member} cannot be negative.`);
    if (v > 2147483647) throw new TypeError(`${prefix}Invalid ${name}. ${member} exceeds implementation limit.`);
    return v;
  };
  const x = int31(init.x ?? 0, "x");
  const y = int31(init.y ?? 0, "y");
  const width = int31(init.width ?? 0, "width");
  const height = int31(init.height ?? 0, "height");
  if (width === 0) throw new TypeError(`${prefix}Invalid ${name}. width must be nonzero.`);
  if (height === 0) throw new TypeError(`${prefix}Invalid ${name}. height must be nonzero.`);
  if (x + width > 2147483647) throw new TypeError(`${prefix}Invalid ${name}. right exceeds implementation limit.`);
  if (y + height > 2147483647) throw new TypeError(`${prefix}Invalid ${name}. bottom exceeds implementation limit.`);
  if (x + width > codedWidth) {
    throw new TypeError(`${prefix}Invalid ${name}. right ${x + width} exceeds codedWidth ${codedWidth}.`);
  }
  if (y + height > codedHeight) {
    throw new TypeError(`${prefix}Invalid ${name}. bottom ${y + height} exceeds codedHeight ${codedHeight}.`);
  }
  return { x, y, width, height };
}

function checkAlignment(format: VideoPixelFormat, rect: Rect, name: string, prefix: string): void {
  for (let i = 0; i < planeCount(format); i++) {
    if (rect.x % sampleWidth(format, i) !== 0) {
      throw new TypeError(`${prefix}Invalid ${name}. x is not sample-aligned in plane ${i}.`);
    }
    if (rect.y % sampleHeight(format, i) !== 0) {
      throw new TypeError(`${prefix}Invalid ${name}. y is not sample-aligned in plane ${i}.`);
    }
  }
}

// Blink's `VideoFrameLayout`: an offset and a stride a plane, tightly packed
// unless the program gave its own, whose rows must fit their strides and
// whose planes must not overlap.
export class FrameLayout {
  readonly offsets: number[] = [];
  readonly strides: number[] = [];
  readonly format: VideoPixelFormat;
  readonly width: number;
  readonly height: number;

  // `read` is the prefix a member of a `PlaneLayout` is refused under, which
  // names the dictionary member the layout came in; `prefix` is the call's.
  constructor(format: VideoPixelFormat, width: number, height: number, given: PlaneLayout[] | undefined,
      prefix: string, read = prefix) {
    this.format = format;
    this.width = width;
    this.height = height;
    const planes = planeCount(format);
    if (given === undefined) {
      let offset = 0;
      for (let i = 0; i < planes; i++) {
        const stride = planeSize(width, sampleWidth(format, i)) * bytesPerElement(format, i);
        this.offsets.push(offset);
        this.strides.push(stride);
        offset += stride * planeSize(height, sampleHeight(format, i));
      }
      return;
    }
    if (given.length !== planes) {
      throw new TypeError(`${prefix}Invalid layout. Expected ${planes} planes, found ${given.length}.`);
    }
    const ends: number[] = [];
    for (let i = 0; i < planes; i++) {
      const offset = enforceRange(given[i]!.offset, "offset", "PlaneLayout", "unsigned long", 0, U32, read);
      const stride = enforceRange(given[i]!.stride, "stride", "PlaneLayout", "unsigned long", 0, U32, read);
      const rows = planeSize(height, sampleHeight(format, i));
      const least = planeSize(width, sampleWidth(format, i)) * bytesPerElement(format, i);
      if (stride < least) {
        throw new TypeError(`${prefix}Invalid layout. Expected plane ${i} to have stride at least ${least}, found ${stride}.`);
      }
      const bytes = stride * rows;
      if (bytes > 2147483647) {
        throw new TypeError(`${prefix}Invalid layout. Plane ${i} with stride ${stride} and height ${rows} exceeds implementation limit.`);
      }
      const end = bytes + offset;
      if (end > U32) {
        throw new TypeError(`${prefix}Invalid layout. Plane ${i} with offset ${offset} and stride ${stride} exceeds implementation limit.`);
      }
      ends.push(end);
      for (let j = 0; j < i; j++) {
        if (offset < ends[j]! && this.offsets[j]! < end) {
          throw new TypeError(`${prefix}Invalid layout. Plane ${i} overlaps with plane ${j}.`);
        }
      }
      this.offsets.push(offset);
      this.strides.push(stride);
    }
  }

  size(): number {
    let size = 0;
    for (let i = 0; i < this.offsets.length; i++) {
      const end = this.offsets[i]! + this.strides[i]! * planeSize(this.height, sampleHeight(this.format, i));
      if (end > size) size = end;
    }
    return size;
  }

  toJSON(): PlaneLayout[] {
    const out: PlaneLayout[] = [];
    for (let i = 0; i < this.offsets.length; i++) out.push({ offset: this.offsets[i]!, stride: this.strides[i]! });
    return out;
  }
}

// A turn in quarters and a mirror, `media::VideoTransformation`: the
// rotation floored, taken modulo a full turn and rounded to the nearest
// quarter with a half rounding up.
function quarterTurns(rotation: number): number {
  const bounded = Math.trunc(Math.floor(rotation) % 360);
  return (Math.trunc((bounded + 360 + 45) / 90) % 4) * 90;
}

function addTransform(base: number, mirrored: boolean, delta: number, deltaMirrored: boolean): [number, boolean] {
  if (mirrored) return [(base + (360 - delta)) % 360, !deltaMirrored];
  return [(base + delta) % 360, deltaMirrored];
}

// The pixels and what describes them, which `media::VideoFrame` is. Never
// changed once made: a `VideoFrame` over another with a new rectangle,
// format or turn is a new one of these over the same bytes.
export class Frame {
  constructor(
    readonly format: VideoPixelFormat,
    readonly bytes: Uint8Array,
    readonly offsets: number[],
    readonly strides: number[],
    readonly codedWidth: number,
    readonly codedHeight: number,
    readonly visible: Rect,
    readonly naturalWidth: number,
    readonly naturalHeight: number,
    readonly colorSpace: VideoColorSpace,
    readonly duration: number | null,
    readonly rotation: number,
    readonly flip: boolean,
  ) {}

  // `WrapVideoFrame`: the same bytes seen through another format, rectangle
  // or size, carrying the colour space and the metadata with it.
  wrap(format: VideoPixelFormat, visible: Rect, naturalWidth: number, naturalHeight: number,
      duration: number | null, rotation: number, flip: boolean): Frame {
    return new Frame(format, this.bytes, this.offsets, this.strides, this.codedWidth, this.codedHeight,
      visible, naturalWidth, naturalHeight, this.colorSpace, duration, rotation, flip);
  }

  // Where a plane's sample at the rectangle's corner is, which is
  // `visible_data` for the visible one.
  at(plane: number, rect: Rect): number {
    return this.offsets[plane]! + Math.trunc(rect.y / sampleHeight(this.format, plane)) * this.strides[plane]!
      + Math.trunc(rect.x / sampleWidth(this.format, plane)) * bytesPerElement(this.format, plane);
  }
}

// A new frame of `format` holding `rect` of the planes `source` describes,
// at a coded size rounded up to the format's sampling as
// `VideoFrame::CreateFrame` rounds it.
export function copyFrame(format: VideoPixelFormat, source: Uint8Array, offsets: number[], strides: number[],
    rect: Rect, naturalWidth: number, naturalHeight: number, colorSpace: VideoColorSpace,
    duration: number | null, rotation: number, flip: boolean): Frame {
  const alignW = alignmentWidth(format), alignH = alignmentHeight(format);
  const codedWidth = Math.ceil(rect.width / alignW) * alignW;
  const codedHeight = Math.ceil(rect.height / alignH) * alignH;
  const layout = new FrameLayout(format, codedWidth, codedHeight, undefined, "");
  const bytes = new Uint8Array(layout.size());
  const planes = planeCount(format);
  for (let i = 0; i < planes; i++) {
    const sw = sampleWidth(format, i), sh = sampleHeight(format, i);
    const from = offsets[i]! + Math.trunc(rect.y / sh) * strides[i]! + Math.trunc(rect.x / sw) * bytesPerElement(format, i);
    const rowBytes = planeSize(rect.width, sw) * bytesPerElement(format, i);
    const rows = planeSize(rect.height, sh);
    raw.copyPlane(source, from, strides[i]!, bytes, layout.offsets[i]!, layout.strides[i]!, rowBytes, rows);
  }
  return new Frame(format, bytes, layout.offsets, layout.strides, codedWidth, codedHeight,
    { x: 0, y: 0, width: rect.width, height: rect.height }, naturalWidth, naturalHeight, colorSpace,
    duration, rotation, flip);
}

const REC709 = new VideoColorSpace({ primaries: "bt709", transfer: "bt709", matrix: "bt709", fullRange: false });
const SRGB = new VideoColorSpace({ primaries: "bt709", transfer: "iec61966-2-1", matrix: "rgb", fullRange: true });
const EMPTY_COLOR_SPACE = new VideoColorSpace();

export function defaultColorSpace(format: VideoPixelFormat): VideoColorSpace {
  return isRGB(format) ? SRGB : REC709;
}

// What the implementation signature takes, every member either overload's
// dictionary has.
interface AnyFrameInit {
  format?: VideoPixelFormat;
  codedWidth?: number;
  codedHeight?: number;
  timestamp?: number;
  duration?: number;
  alpha?: AlphaOption;
  layout?: PlaneLayout[];
  visibleRect?: DOMRectInit;
  rotation?: number;
  flip?: boolean;
  displayWidth?: number;
  displayHeight?: number;
  colorSpace?: VideoColorSpaceInit;
  transfer?: ArrayBuffer[];
  metadata?: VideoFrameMetadata;
}

const CONSTRUCT = "Failed to construct 'VideoFrame': ";

function displaySize(init: AnyFrameInit): [number, number] {
  if (init.displayWidth === undefined) throw new TypeError(`${CONSTRUCT}displayHeight specified without displayWidth.`);
  if (init.displayHeight === undefined) throw new TypeError(`${CONSTRUCT}displayWidth specified without displayHeight.`);
  const w = init.displayWidth, h = init.displayHeight;
  if (w === 0) throw new TypeError(`${CONSTRUCT}displayWidth must be nonzero.`);
  if (h === 0) throw new TypeError(`${CONSTRUCT}displayHeight must be nonzero.`);
  if (w > MAX_DIMENSION || h > MAX_DIMENSION || w * h > MAX_CANVAS) {
    throw new TypeError(`${CONSTRUCT}Invalid display size (${w}, ${h}); exceeds implementation limit.`);
  }
  return [w, h];
}

export class VideoFrame {
  _frame: Frame | null;
  readonly _timestamp: number;
  readonly _duration: number | null;
  _codedRect: DOMRectReadOnly | null = null;
  _visibleRect: DOMRectReadOnly | null = null;

  constructor(image: VideoFrame | ImageBitmap | OffscreenCanvas, init?: VideoFrameInit);
  constructor(data: AllowSharedBufferSource, init: VideoFrameBufferInit);
  constructor(source: VideoFrame | ImageBitmap | OffscreenCanvas | AllowSharedBufferSource, given?: AnyFrameInit) {
    const init: AnyFrameInit = given ?? {};
    this._frame = null;
    if (source instanceof VideoFrame) {
      const made = fromFrame(source, init);
      this._frame = made;
      this._timestamp = init.timestamp !== undefined ? longLong(init.timestamp) : source._timestamp;
      this._duration = made.duration;
      return;
    }
    if (source instanceof ImageBitmap || source instanceof OffscreenCanvas) {
      const [made, timestamp] = fromCanvas(source, init);
      this._frame = made;
      this._timestamp = timestamp;
      this._duration = made.duration;
      return;
    }
    const [frame, timestamp] = fromBytes(source, init);
    this._frame = frame;
    this._timestamp = timestamp;
    this._duration = frame.duration;
  }

  get format(): VideoPixelFormat | null { return this._frame === null ? null : this._frame.format; }
  get codedWidth(): number { return this._frame === null ? 0 : this._frame.codedWidth; }
  get codedHeight(): number { return this._frame === null ? 0 : this._frame.codedHeight; }

  get codedRect(): DOMRectReadOnly | null {
    const f = this._frame;
    if (f === null) return null;
    if (this._codedRect === null) this._codedRect = new DOMRectReadOnly(0, 0, f.codedWidth, f.codedHeight);
    return this._codedRect;
  }

  get visibleRect(): DOMRectReadOnly | null {
    const f = this._frame;
    if (f === null) return null;
    if (this._visibleRect === null) {
      this._visibleRect = new DOMRectReadOnly(f.visible.x, f.visible.y, f.visible.width, f.visible.height);
    }
    return this._visibleRect;
  }

  get rotation(): number { return this._frame === null ? 0 : this._frame.rotation; }
  get flip(): boolean { return this._frame === null ? false : this._frame.flip; }

  get displayWidth(): number {
    const f = this._frame;
    if (f === null) return 0;
    return f.rotation === 0 || f.rotation === 180 ? f.naturalWidth : f.naturalHeight;
  }

  get displayHeight(): number {
    const f = this._frame;
    if (f === null) return 0;
    return f.rotation === 0 || f.rotation === 180 ? f.naturalHeight : f.naturalWidth;
  }

  get timestamp(): number { return this._timestamp; }
  get duration(): number | null { return this._duration; }

  get colorSpace(): VideoColorSpace {
    return this._frame === null ? EMPTY_COLOR_SPACE : this._frame.colorSpace;
  }

  metadata(): VideoFrameMetadata {
    if (this._frame === null) {
      throw domException("InvalidStateError", "Failed to execute 'metadata' on 'VideoFrame': VideoFrame is closed.");
    }
    return {};
  }

  allocationSize(options: VideoFrameCopyToOptions = {}): number {
    const prefix = "Failed to execute 'allocationSize' on 'VideoFrame': ";
    const f = this._frame;
    if (f === null) throw domException("InvalidStateError", `${prefix}VideoFrame is closed.`);
    return parseCopy(f, options, prefix).layout.size();
  }

  async copyTo(destination: AllowSharedBufferSource, options: VideoFrameCopyToOptions = {}): Promise<PlaneLayout[]> {
    const prefix = "Failed to execute 'copyTo' on 'VideoFrame': ";
    const f = this._frame;
    if (f === null) throw domException("InvalidStateError", `${prefix}Cannot copy closed VideoFrame.`);
    const parsed = parseCopy(f, options, prefix);
    const layout = parsed.layout;
    const dest = bytesOf(destination);
    if (dest === null) throw new TypeError(`${prefix}destination is detached.`);
    if (dest.byteLength < layout.size()) throw new TypeError(`${prefix}destination is not large enough.`);
    if (options.format !== undefined) {
      if (!isRGB(layout.format)) {
        throw domException("NotSupportedError", `${prefix}copyTo() doesn't support explicit copy to non-RGB formats. `
          + "Remove format parameter to use VideoFrame's pixel format.");
      }
      toRGB(f, parsed.rect, layout, dest, options.colorSpace ?? "srgb", prefix);
    } else {
      copyPlanes(f, parsed.rect, layout, dest);
    }
    return layout.toJSON();
  }

  clone(): VideoFrame {
    const f = this._frame;
    if (f === null) {
      throw domException("InvalidStateError", "Failed to execute 'clone' on 'VideoFrame': Cannot clone closed VideoFrame.");
    }
    return new VideoFrame(this);
  }

  close(): void {
    this._frame = null;
    this._codedRect = null;
    this._visibleRect = null;
  }

  // What a canvas draws, which is what `CreateImageFromVideoFrame` makes:
  // the visible rectangle as `copyTo` writes it in RGBA, turned and
  // mirrored as the frame says, and scaled to the size it is shown at with
  // the filter a canvas draws at by default. Null once closed.
  _canvasImage(): SkiaValue | null {
    const f = this._frame;
    if (f === null) return null;
    const prefix = "Failed to execute 'drawImage': ";
    const parsed = parseCopy(f, { format: "RGBA" }, prefix);
    const rgba = new Uint8Array(parsed.layout.size());
    toRGB(f, parsed.rect, parsed.layout, rgba, "srgb", prefix);
    const [turned, width, height] = orient(rgba, parsed.rect.width, parsed.rect.height, f.rotation, f.flip);
    const image = canvasRaw.imagePixels(new Uint8ClampedArray(turned.buffer, turned.byteOffset, turned.byteLength),
      width, height);
    const shownWidth = this.displayWidth, shownHeight = this.displayHeight;
    if (shownWidth === width && shownHeight === height) return image;
    return canvasRaw.imageDerive(canvasRaw.sharedContext(), image, new Float64Array([0, 0, width, height]),
      shownWidth, shownHeight, 0, 1, 1);
  }

  _canvasWidth(): number { return this.displayWidth; }
  _canvasHeight(): number { return this.displayHeight; }
  _externalWidth(): number { return this.displayWidth; }
  _externalHeight(): number { return this.displayHeight; }
  _copyExternalImage(queue: GPUQueue, copy: GPUExternalImageCopy): void {
    const image = this._canvasImage();
    if (image === null) {
      throw domException("InvalidStateError", "Failed to execute 'copyExternalImageToTexture': The VideoFrame has been closed.");
    }
    _copySkiaImageToTexture(image, queue, copy);
  }
}

// Pixels of four bytes turned clockwise by `rotation` and then mirrored
// left to right where `flip` says, which is the order Chrome paints a
// transformed frame in.
function orient(pixels: Uint8Array, width: number, height: number, rotation: number, flip: boolean):
    [Uint8Array, number, number] {
  if (rotation === 0 && !flip) return [pixels, width, height];
  const quarter = rotation === 90 || rotation === 270;
  const outWidth = quarter ? height : width, outHeight = quarter ? width : height;
  const out = new Uint8Array(pixels.length);
  for (let y = 0; y < outHeight; y++) {
    for (let x = 0; x < outWidth; x++) {
      const tx = flip ? outWidth - 1 - x : x;
      let sx = tx, sy = y;
      if (rotation === 90) { sx = y; sy = height - 1 - tx; }
      else if (rotation === 180) { sx = width - 1 - tx; sy = height - 1 - y; }
      else if (rotation === 270) { sx = width - 1 - y; sy = tx; }
      const from = (sy * width + sx) * 4, to = (y * outWidth + x) * 4;
      out[to] = pixels[from]!;
      out[to + 1] = pixels[from + 1]!;
      out[to + 2] = pixels[from + 2]!;
      out[to + 3] = pixels[from + 3]!;
    }
  }
  return [out, outWidth, outHeight];
}

// A frame of what an image or a canvas holds now, which is Chrome's software
// path: the pixels read as it draws them, premultiplied BGRA whatever the
// format says, in sRGB, with the size the image has.
function fromCanvas(source: ImageBitmap | OffscreenCanvas, init: AnyFrameInit): [Frame, number] {
  const dict = "VideoFrameInit";
  let handle: SkiaValue;
  if (source instanceof ImageBitmap) {
    const held = source._handleOrNull();
    if (held === null) throw domException("InvalidStateError", `${CONSTRUCT}The image source is detached`);
    handle = held;
  } else {
    if (source.width === 0 || source.height === 0) {
      throw domException("InvalidStateError",
        `${CONSTRUCT}The image argument is an OffscreenCanvas element with a width or height of 0.`);
    }
    handle = source._imageOrTransparent();
  }
  if (init.timestamp === undefined) throw new TypeError(`${CONSTRUCT}VideoFrameInit must provide timestamp`);
  const alpha = enumMember(init.alpha ?? "keep", ["keep", "discard"], "alpha", dict, "AlphaOption", CONSTRUCT);
  if (init.displayHeight !== undefined) enforceRange(init.displayHeight, "displayHeight", dict, "unsigned long", 0, U32, CONSTRUCT);
  if (init.displayWidth !== undefined) enforceRange(init.displayWidth, "displayWidth", dict, "unsigned long", 0, U32, CONSTRUCT);
  const duration = init.duration === undefined ? null : unsignedLongLong(init.duration);
  const rotation = finiteDouble(init.rotation ?? 0, "rotation", dict, CONSTRUCT);
  const timestamp = longLong(init.timestamp);
  const width = canvasRaw.imageWidth(handle), height = canvasRaw.imageHeight(handle);
  const format: VideoPixelFormat = alpha === "discard" ? "BGRX" : "BGRA";
  let visible: Rect = { x: 0, y: 0, width, height };
  if (init.visibleRect !== undefined) {
    visible = toRect(init.visibleRect, "visibleRect", width, height, CONSTRUCT);
    checkAlignment(format, visible, "visibleRect", CONSTRUCT);
  }
  let natural: [number, number] = [visible.width, visible.height];
  if (init.displayWidth !== undefined || init.displayHeight !== undefined) natural = displaySize(init);
  const bytes = canvasRaw.imageRead(handle, 0, 0, width, height, 1, 1, 0, 0);
  const frame = new Frame(format, bytes, [0], [width * 4], width, height, visible, natural[0], natural[1], SRGB,
    duration, quarterTurns(rotation), init.flip ?? false);
  return [frame, timestamp];
}

// `TransferArrayBufferForSpan`: every buffer in the list checked, then all
// of them detached, and the bytes of the one holding `span` kept.
function transferForSpan(list: ArrayBuffer[] | undefined, span: Uint8Array): Uint8Array | null {
  if (list === undefined) return null;
  for (let i = 0; i < list.length; i++) {
    const buffer = list[i]!;
    if (buffer.detached) throw domException("DataCloneError", `${CONSTRUCT}Cannot detach ArrayBuffer`);
    for (let j = 0; j < i; j++) {
      if (list[j] === buffer) {
        throw domException("DataCloneError", `${CONSTRUCT}Duplicate ArrayBuffers in the transfer list`);
      }
    }
  }
  const storage = span.buffer, start = span.byteOffset, length = span.byteLength;
  let taken: Uint8Array | null = null;
  for (const buffer of list) {
    const moved = buffer.transfer();
    if (taken === null && length > 0 && storage === buffer) taken = new Uint8Array(moved, start, length);
  }
  return taken;
}

function fromBytes(data: AllowSharedBufferSource, init: AnyFrameInit): [Frame, number] {
  const dict = "VideoFrameBufferInit";
  // Every member converted in code point order before anything else is
  // asked, which decides which of two bad members is reported.
  const codedHeight = enforceRange(init.codedHeight ?? 0, "codedHeight", dict, "unsigned long", 0, U32, CONSTRUCT);
  const codedWidth = enforceRange(init.codedWidth ?? 0, "codedWidth", dict, "unsigned long", 0, U32, CONSTRUCT);
  const colorInit = init.colorSpace;
  const color = colorInit === undefined ? null : colorSpaceOf(colorInit, nested(CONSTRUCT, "colorSpace", dict));
  if (init.displayHeight !== undefined) enforceRange(init.displayHeight, "displayHeight", dict, "unsigned long", 0, U32, CONSTRUCT);
  if (init.displayWidth !== undefined) enforceRange(init.displayWidth, "displayWidth", dict, "unsigned long", 0, U32, CONSTRUCT);
  const duration = init.duration === undefined ? null
    : enforceRange(init.duration, "duration", dict, "unsigned long long", 0, I53, CONSTRUCT);
  const format = enumMember(init.format ?? ("" as VideoPixelFormat), CHROME_FORMATS, "format", dict, "VideoPixelFormat", CONSTRUCT);
  const rotation = finiteDouble(init.rotation ?? 0, "rotation", dict, CONSTRUCT);
  const timestamp = enforceRange(init.timestamp ?? 0, "timestamp", dict, "long long", -I53, I53, CONSTRUCT);

  if (codedWidth === 0) throw new TypeError(`${CONSTRUCT}codedWidth must be nonzero.`);
  if (codedHeight === 0) throw new TypeError(`${CONSTRUCT}codedHeight must be nonzero.`);
  if (codedWidth > MAX_DIMENSION || codedHeight > MAX_DIMENSION || codedWidth * codedHeight > MAX_CANVAS) {
    throw new TypeError(`${CONSTRUCT}Coded size ${codedWidth} x ${codedHeight} exceeds implementation limit.`);
  }
  let visible: Rect = { x: 0, y: 0, width: codedWidth, height: codedHeight };
  if (init.visibleRect !== undefined) {
    visible = toRect(init.visibleRect, "visibleRect", codedWidth, codedHeight, CONSTRUCT);
    checkAlignment(format, visible, "visibleRect", CONSTRUCT);
  }
  const layout = new FrameLayout(format, codedWidth, codedHeight, init.layout, CONSTRUCT,
    nested(CONSTRUCT, "layout", dict));
  const bytes = bytesOf(data);
  if (bytes === null) throw new TypeError(`${CONSTRUCT}data is detached.`);
  if (bytes.byteLength < layout.size()) throw new TypeError(`${CONSTRUCT}data is not large enough.`);

  // A transferred buffer is taken rather than copied, and the frame wraps
  // it where it is.
  const taken = transferForSpan(init.transfer, bytes);

  let natural: [number, number] = [visible.width, visible.height];
  if (init.displayWidth !== undefined || init.displayHeight !== undefined) natural = displaySize(init);
  const space = color ?? defaultColorSpace(format);
  const turns = quarterTurns(rotation);
  const flip = init.flip ?? false;
  if (taken !== null) {
    const frame = new Frame(format, taken, layout.offsets, layout.strides, codedWidth, codedHeight, visible,
      natural[0], natural[1], space, duration, turns, flip);
    return [frame, timestamp];
  }
  const frame = copyFrame(format, bytes, layout.offsets, layout.strides, visible, natural[0], natural[1], space,
    duration, turns, flip);
  return [frame, timestamp];
}

function fromFrame(source: VideoFrame, init: AnyFrameInit): Frame {
  const dict = "VideoFrameInit";
  const alpha = enumMember(init.alpha ?? "keep", ["keep", "discard"], "alpha", dict, "AlphaOption", CONSTRUCT);
  if (init.displayHeight !== undefined) enforceRange(init.displayHeight, "displayHeight", dict, "unsigned long", 0, U32, CONSTRUCT);
  if (init.displayWidth !== undefined) enforceRange(init.displayWidth, "displayWidth", dict, "unsigned long", 0, U32, CONSTRUCT);
  const duration = init.duration === undefined ? null : unsignedLongLong(init.duration);
  const rotation = finiteDouble(init.rotation ?? 0, "rotation", dict, CONSTRUCT);
  const f = source._frame;
  if (f === null) throw domException("InvalidStateError", `${CONSTRUCT}The VideoFrame has been closed`);

  const flip = init.flip ?? false;
  const turns = quarterTurns(rotation);
  const transformed = turns !== 0 || flip;
  const forceOpaque = alpha === "discard" && !isOpaque(f.format);
  const format = forceOpaque ? opaqueOf(f.format) : f.format;

  let visible = f.visible;
  let naturalWidth = f.naturalWidth, naturalHeight = f.naturalHeight;
  if (init.visibleRect !== undefined) {
    visible = toRect(init.visibleRect, "visibleRect", f.codedWidth, f.codedHeight, CONSTRUCT);
    checkAlignment(format, visible, "visibleRect", CONSTRUCT);
  }
  if (init.displayWidth !== undefined || init.displayHeight !== undefined) {
    [naturalWidth, naturalHeight] = displaySize(init);
  } else if (init.visibleRect !== undefined) {
    // Chrome divides the sizes as integers before it scales by them.
    const widthScale = Math.trunc(f.naturalWidth / f.visible.width);
    const heightScale = Math.trunc(f.naturalHeight / f.visible.height);
    naturalWidth = Math.round(visible.width * widthScale);
    naturalHeight = Math.round(visible.height * heightScale);
    if (naturalWidth === 0) throw new TypeError(`${CONSTRUCT}computed displayWidth must be nonzero`);
    if (naturalHeight === 0) throw new TypeError(`${CONSTRUCT}computed displayHeight must be nonzero`);
  }
  if (duration === null && !forceOpaque && init.visibleRect === undefined && !transformed
      && init.displayWidth === undefined) {
    return f;
  }
  let rot = f.rotation, mirrored = f.flip;
  if (transformed) [rot, mirrored] = addTransform(f.rotation, f.flip, turns, flip);
  return f.wrap(format, visible, naturalWidth, naturalHeight, duration ?? f.duration, rot, mirrored);
}

interface ParsedCopy { layout: FrameLayout; rect: Rect; }

// `ParseCopyToOptions`: the format and rectangle a copy writes, and where
// each plane of it goes.
function parseCopy(f: Frame, options: VideoFrameCopyToOptions, prefix: string): ParsedCopy {
  let format = f.format;
  if (options.format !== undefined) {
    format = enumMember(options.format, CHROME_FORMATS, "format", "VideoFrameCopyToOptions", "VideoPixelFormat", prefix);
  }
  const space = options.colorSpace;
  if (space !== undefined && space !== "srgb" && space !== "display-p3") {
    throw domException("NotSupportedError", `${prefix}This pixel conversion to this color space is not supported.`);
  }
  if (format !== f.format && !isRGB(format)) {
    throw domException("NotSupportedError", `${prefix}This pixel format conversion is not supported.`);
  }
  let rect = f.visible;
  if (options.rect !== undefined) rect = toRect(options.rect, "rect", f.codedWidth, f.codedHeight, prefix);
  checkAlignment(format, rect, options.rect !== undefined ? "rect" : "visibleRect", prefix);
  const layout = new FrameLayout(format, rect.width, rect.height, options.layout, prefix,
    nested(prefix, "layout", "VideoFrameCopyToOptions"));
  return { layout, rect };
}

// `CopyMappablePlanes`: each plane's rows under the rectangle, into the
// layout.
function copyPlanes(f: Frame, rect: Rect, layout: FrameLayout, dest: Uint8Array): void {
  const format = layout.format;
  for (let i = 0; i < layout.offsets.length; i++) {
    const sw = sampleWidth(format, i), sh = sampleHeight(format, i);
    const rowBytes = planeSize(rect.width, sw) * bytesPerElement(format, i);
    raw.copyPlane(f.bytes, f.at(i, rect), f.strides[i]!, dest, layout.offsets[i]!, layout.strides[i]!, rowBytes,
      planeSize(rect.height, sh));
  }
}

const PRIMARIES_CODE: Record<string, number> = { bt709: 1, bt470bg: 2, smpte170m: 3, bt2020: 4, smpte432: 5 };
const TRANSFER_CODE: Record<string, number> = {
  bt709: 1, smpte170m: 2, "iec61966-2-1": 3, linear: 4, pq: 5, hlg: 6,
};
const MATRIX_CODE: Record<string, number> = { rgb: 1, bt709: 2, bt470bg: 3, smpte170m: 4, "bt2020-ncl": 5 };

// The numbers a conversion needs, in the order `runtime/video_frame.c`
// reads them: what the source is and where its planes start, what the
// destination is, and both colour spaces.
function convertParams(f: Frame, rect: Rect, layout: FrameLayout, target: PredefinedColorSpace): Float64Array {
  const p = new Float64Array(24);
  const cs = f.colorSpace;
  p[0] = formatCode(f.format);
  p[1] = rect.width;
  p[2] = rect.height;
  // `visible_data` rounds the corner down to the format's sampling for every
  // plane, luma included, so a rectangle aligned only for an RGB destination
  // starts where the chroma does, a pixel or a row before where it says.
  const corner: Rect = {
    x: rect.x - rect.x % alignmentWidth(f.format), y: rect.y - rect.y % alignmentHeight(f.format),
    width: rect.width, height: rect.height,
  };
  for (let i = 0; i < planeCount(f.format); i++) {
    p[3 + i] = f.at(i, corner);
    p[7 + i] = f.strides[i]!;
  }
  p[11] = layout.offsets[0]!;
  p[12] = layout.strides[0]!;
  p[13] = formatCode(layout.format);
  p[14] = cs.primaries === null ? 0 : PRIMARIES_CODE[cs.primaries] ?? 0;
  p[15] = cs.transfer === null ? 0 : TRANSFER_CODE[cs.transfer] ?? 0;
  p[16] = cs.matrix === null ? 0 : MATRIX_CODE[cs.matrix] ?? 0;
  p[17] = cs.fullRange === null ? 0 : cs.fullRange ? 2 : 1;
  p[18] = target === "display-p3" ? 1 : 0;
  return p;
}

// `ConvertAndCopyToRGB`: a plain copy where nothing changes, and otherwise
// the frame drawn into the destination as Chrome's canvas draws it.
function toRGB(f: Frame, rect: Rect, layout: FrameLayout, dest: Uint8Array, target: PredefinedColorSpace,
    prefix: string): void {
  // An HDR frame drawn into an SDR target goes through Skia's global tone
  // map as well, which is not built, and a copy that skipped it would be the
  // wrong pixels rather than none.
  const t = f.colorSpace;
  if ((t.transfer === "pq" || t.transfer === "hlg") && t.primaries !== null && t.matrix !== null && t.fullRange !== null) {
    throw domException("NotSupportedError",
      `${prefix}Converting a ${t.transfer === "pq" ? "PQ" : "HLG"} frame to RGB is not built: it needs Skia's tone map.`);
  }
  raw.frameToRGB(f.bytes, convertParams(f, rect, layout, target), dest);
}
