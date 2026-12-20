// Canvas 2D, as the standard spells it, over Skia Graphite.
//
// Every canvas on a thread draws through one Skia context on one device:
// `OffscreenCanvas` makes the device the first time it is asked for one, and
// `getContext(window)` configures the window's WebGPU surface on the same
// device, so an image one canvas made can be drawn by any other and a program
// has one adapter, one device and one queue however many canvases it draws
// into. `docs/design/canvas.md` is why that is the whole design.
//
// The pinned `html.idl` is what this is held to: the gate's `canvas` group
// writes a program naming every member the standard declares for the 2D
// context, `OffscreenCanvas`, `ImageData`, `ImageBitmap` and the rest, and the
// compiler checks it against this file.

import * as raw from "ferrits:canvas/raw";
import { GPUAdapterInfo, GPUCanvasContext, GPUDevice, GPUTextureUsage, gpu,
  type GPUCanvasAlphaMode, type GPUExternalImageCopy, type GPUPresentMode,
  type GPUQueue, type GPUTexture } from "ferrits:webgpu";
import type { Window, WindowEvent, WindowEventListenerOptions } from "ferrits:window";
import { toDOMEvent } from "../window/events.ts";
import { DOMMatrix, DOMRect, type DOMMatrix2DInit, type DOMPointInit } from "ferrits:geometry";
import { parseColour, serialiseColour } from "./colour.ts";
import { parseFont, type Font } from "./font.ts";

/// The default `font`, which every context starts with and `reset()` and a
/// resize go back to.
const DEFAULT_FONT = "10px sans-serif";

/// A CSS length in pixels, which is what `letterSpacing` and `wordSpacing`
/// take. A value the grammar does not allow leaves the property alone, which
/// is what `NaN` says to the caller.
function cssLength(value: string, base: number): number {
  const text = value.trim().toLowerCase();
  if (text === "normal") return 0;
  const n = Number.parseFloat(text);
  if (!Number.isFinite(n)) return Number.NaN;
  if (text.endsWith("px") || text === "0") return n;
  if (text.endsWith("rem") || text.endsWith("em")) return n * base;
  if (text.endsWith("pt")) return n * 4 / 3;
  return Number.NaN;
}

function domError(name: string, message: string): DOMException {
  return new DOMException(message, name);
}

/// `[EnforceRange] unsigned long long`, which a width and a height are.
function enforceRange(value: number, what: string): number {
  if (!Number.isFinite(value)) throw new TypeError(what + " is not a finite number");
  const n = Math.trunc(value);
  if (n < 0 || n > Number.MAX_SAFE_INTEGER) throw new TypeError(what + " is out of range");
  return n;
}

// The geometry the 2D context takes and answers is the Geometry Interfaces',
// and is exported from here as well for a program that imports it with the
// rest of the canvas.
export { DOMMatrix, type DOMMatrix2DInit, type DOMPointInit };

/// The six numbers a `DOMMatrix2DInit` comes to, in the standard's order,
/// with the check that `a` and `m11` and the rest agree where both are given.
function matrixOf(init: DOMMatrix2DInit): Float64Array {
  const pick = (short: number | undefined, long: number | undefined, fallback: number,
      name: string): number => {
    if (short !== undefined && long !== undefined && short !== long
        && !(Number.isNaN(short) && Number.isNaN(long))) {
      throw new TypeError("DOMMatrix2DInit gives " + name + " two different values");
    }
    return short ?? long ?? fallback;
  };
  return new Float64Array([
    pick(init.a, init.m11, 1, "a"), pick(init.b, init.m12, 0, "b"),
    pick(init.c, init.m21, 0, "c"), pick(init.d, init.m22, 1, "d"),
    pick(init.e, init.m41, 0, "e"), pick(init.f, init.m42, 0, "f"),
  ]);
}

function finiteMatrix(m: Float64Array): boolean {
  for (let i = 0; i < 6; i++) if (!Number.isFinite(m[i]!)) return false;
  return true;
}

/// `roundRect`'s radii, resolved the way the standard resolves them: one to
/// four of them, each a number or a point, spread over the four corners and
/// written as eight numbers, an x and a y a corner from the upper left
/// clockwise. Null where one is not finite, which draws nothing.
function radiiOf(radii: number | DOMPointInit | (number | DOMPointInit)[]): Float64Array | null {
  const list: (number | DOMPointInit)[] = [];
  if (Array.isArray(radii)) {
    for (const r of radii) list.push(r);
  } else {
    list.push(radii);
  }
  if (list.length < 1 || list.length > 4) {
    throw new RangeError("roundRect takes one to four radii, not " + list.length);
  }
  const xs: number[] = [];
  const ys: number[] = [];
  for (const r of list) {
    let x: number, y: number;
    if (typeof r === "number") {
      x = r;
      y = r;
    } else {
      x = r.x ?? 0;
      y = r.y ?? 0;
    }
    if (!Number.isFinite(x) || !Number.isFinite(y)) return null;
    if (x < 0 || y < 0) throw new RangeError("a roundRect radius is negative");
    xs.push(x);
    ys.push(y);
  }
  // One radius is every corner; two are the diagonals; three are the upper
  // left, the pair across, and the lower right.
  const order: number[] = list.length === 1 ? [0, 0, 0, 0]
    : list.length === 2 ? [0, 1, 0, 1]
    : list.length === 3 ? [0, 1, 2, 1]
    : [0, 1, 2, 3];
  const out = new Float64Array(8);
  for (let corner = 0; corner < 4; corner++) {
    out[corner * 2] = xs[order[corner]!]!;
    out[corner * 2 + 1] = ys[order[corner]!]!;
  }
  return out;
}

export interface CanvasRenderingContext2DSettings {
  alpha?: boolean;
  desynchronized?: boolean;
  colorSpace?: PredefinedColorSpace;
  colorType?: CanvasColorType;
  willReadFrequently?: boolean;
}

/// The settings a context was made with, every one of them filled in, which
/// is what `getContextAttributes` answers.
function settledSettings(given: CanvasRenderingContext2DSettings | null | undefined):
    CanvasRenderingContext2DSettings {
  const colorSpace = given?.colorSpace ?? "srgb";
  if (colorSpace !== "srgb" && colorSpace !== "display-p3") {
    throw new TypeError("Unknown canvas colorSpace '" + String(colorSpace) + "'");
  }
  const colorType = given?.colorType ?? "unorm8";
  if (colorType !== "unorm8" && colorType !== "float16") {
    throw new TypeError("Unknown canvas colorType '" + String(colorType) + "'");
  }
  return {
    alpha: given?.alpha ?? true,
    desynchronized: given?.desynchronized ?? false,
    colorSpace,
    colorType,
    willReadFrequently: given?.willReadFrequently ?? false,
  };
}

/// The 2D drawing state and every member the standard gives a context, which
/// `CanvasRenderingContext2D` and `OffscreenCanvasRenderingContext2D` both
/// are: the two differ only in what `canvas` answers.
class CanvasContextState {
  private _fill = 0xff000000;
  private _stroke = 0xff000000;
  // The last string each style was set from, so that setting the same one
  // again, which a draw loop does every frame, parses nothing.
  private _fillSource = "#000000";
  private _strokeSource = "#000000";
  // Strings already parsed into colours. A frame that cycles through a
  // palette sets the same handful of strings thousands of times, and a
  // parse is a lower-casing and a walk over every character; Chromium keeps
  // the same cache on its context. Emptied rather than evicted when full,
  // which a palette never makes it.
  private readonly _colours = new Map<string, number>();
  private _lineWidth = 1;
  private _font: Font = parseFont(DEFAULT_FONT, 10)!;
  private _lineCap: CanvasLineCap = "butt";
  private _lineJoin: CanvasLineJoin = "miter";
  private _miterLimit = 10;
  private _alpha = 1;
  private _align: CanvasTextAlign = "start";
  private _baseline: CanvasTextBaseline = "alphabetic";
  private _metrics = new Float64Array(12);
  private _matrix = new Float64Array(6);
  private _fillPaint: CanvasGradient | CanvasPattern | null = null;
  private _strokePaint: CanvasGradient | CanvasPattern | null = null;
  private _dash = new Float64Array(0);
  private _dashOffset = 0;
  private _composite: GlobalCompositeOperation = "source-over";
  private _shadowColour = 0;
  private _shadowBlur = 0;
  private _shadowX = 0;
  private _shadowY = 0;
  private _smoothing = true;
  private _quality: ImageSmoothingQuality = "low";
  private _filter = "none";
  private _letterSpacing = "0px";
  private _wordSpacing = "0px";
  private _direction: CanvasDirection = "inherit";
  private _kerning: CanvasFontKerning = "auto";
  private _caps: CanvasFontVariantCaps = "normal";
  private _stretch: CanvasFontStretch = "normal";
  private _rendering: CanvasTextRendering = "auto";
  private _lang = "inherit";
  private readonly _settings: CanvasRenderingContext2DSettings;
  // Never reassigned: a new frame or a new size swaps the surface under this
  // handle in the shim, so a draw borrows it rather than counting it, which
  // was an increment and a release on every call.
  readonly _handle: SkiaValue;

  /// The defaults go onto the canvas rather than only into the fields.
  /// Skia's own are not the standard's: a fresh `SkFont` is sixteen pixels
  /// of the platform's default family where the standard says ten, so a
  /// program that never assigns `font` used to read one size and draw
  /// another.
  constructor(handle: SkiaValue, settings: CanvasRenderingContext2DSettings) {
    this._handle = handle;
    this._settings = settings;
    this._push();
  }

  /// The name a message says the call was on, which is the subclass's.
  _interfaceName(): string { return "CanvasRenderingContext2D"; }

  /// Every property written onto the surface, which is the context's state
  /// on the shim's side. Once when the context is made and again when it
  /// goes back to its defaults: a page's context keeps its state across
  /// frames, and so does the shim's, the frame being swapped under it.
  private _push(): void {
    const handle = this._handle;
    raw.setFill(handle, this._fill);
    raw.setStroke(handle, this._stroke, this._lineWidth);
    raw.setLineStyle(handle, CAP[this._lineCap] ?? 0, JOIN[this._lineJoin] ?? 0, this._miterLimit);
    raw.setAlpha(handle, this._alpha);
    raw.setTextAlign(handle, ALIGN[this._align] ?? 3, BASELINE[this._baseline] ?? 3);
    this._applyFont();
    this._textStyle();
    if (this._lang !== "inherit") raw.setLang(handle, this._lang);
    raw.setComposite(handle, COMPOSITE[this._composite] ?? 0);
    raw.setShadow(handle, this._shadowColour, this._shadowBlur, this._shadowX, this._shadowY);
    if (this._dash.length > 0) raw.setLineDash(handle, this._dash, this._dashOffset);
    raw.setSmoothing(handle, this._smoothing ? 1 : 0, QUALITY[this._quality] ?? 0);
    if (this._filter !== "none") raw.setFilter(handle, parseFilter(this._filter));
    if (this._fillPaint !== null) raw.setFillPaint(handle, this._fillPaint._handle);
    if (this._strokePaint !== null) raw.setStrokePaint(handle, this._strokePaint._handle);
  }

  /// Every property back to its default. `reset()` and a resized canvas
  /// both come here.
  _defaults(): void {
    this._fill = 0xff000000;
    this._stroke = 0xff000000;
    this._fillSource = "#000000";
    this._strokeSource = "#000000";
    this._lineWidth = 1;
    this._font = parseFont(DEFAULT_FONT, 10)!;
    this._lineCap = "butt";
    this._lineJoin = "miter";
    this._miterLimit = 10;
    this._alpha = 1;
    this._align = "start";
    this._baseline = "alphabetic";
    this._fillPaint = null;
    this._strokePaint = null;
    this._dash = new Float64Array(0);
    this._dashOffset = 0;
    this._composite = "source-over";
    this._shadowColour = 0;
    this._shadowBlur = 0;
    this._shadowX = 0;
    this._shadowY = 0;
    this._smoothing = true;
    this._quality = "low";
    this._filter = "none";
    this._letterSpacing = "0px";
    this._wordSpacing = "0px";
    this._direction = "inherit";
    this._kerning = "auto";
    this._caps = "normal";
    this._stretch = "normal";
    this._rendering = "auto";
    this._lang = "inherit";
    this._push();
  }

  getContextAttributes(): CanvasRenderingContext2DSettings {
    return {
      alpha: this._settings.alpha, desynchronized: this._settings.desynchronized,
      colorSpace: this._settings.colorSpace, colorType: this._settings.colorType,
      willReadFrequently: this._settings.willReadFrequently,
    };
  }

  // ---- styles -----------------------------------------------------------

  get fillStyle(): string | CanvasGradient | CanvasPattern {
    if (this._fillPaint !== null) return this._fillPaint;
    return serialiseColour(this._fill);
  }
  set fillStyle(value: string | CanvasGradient | CanvasPattern) {
    if (typeof value === "string") {
      if (this._fillPaint === null && value === this._fillSource) return;
      const parsed = this._colour(value);
      // What the standard says of a value it cannot parse: the style stays
      // as it was, gradient and all.
      if (parsed < 0) return;
      this._fillPaint = null;
      this._fillSource = value;
      this._fill = parsed;
      raw.setFill(this._handle, parsed);
      return;
    }
    this._fillPaint = value;
    raw.setFillPaint(this._handle, value._handle);
  }

  get strokeStyle(): string | CanvasGradient | CanvasPattern {
    if (this._strokePaint !== null) return this._strokePaint;
    return serialiseColour(this._stroke);
  }
  set strokeStyle(value: string | CanvasGradient | CanvasPattern) {
    if (typeof value === "string") {
      if (this._strokePaint === null && value === this._strokeSource) return;
      const parsed = this._colour(value);
      if (parsed < 0) return;
      this._strokePaint = null;
      this._strokeSource = value;
      this._stroke = parsed;
      raw.setStroke(this._handle, parsed, this._lineWidth);
      return;
    }
    this._strokePaint = value;
    raw.setStrokePaint(this._handle, value._handle);
  }

  private _colour(value: string): number {
    const known = this._colours.get(value);
    if (known !== undefined) return known;
    const parsed = parseColour(value);
    if (this._colours.size >= 64) this._colours.clear();
    this._colours.set(value, parsed);
    return parsed;
  }

  createLinearGradient(x0: number, y0: number, x1: number, y1: number): CanvasGradient {
    return new CanvasGradient(raw.gradient(0, new Float64Array([x0, y0, x1, y1])));
  }

  createRadialGradient(x0: number, y0: number, r0: number, x1: number, y1: number,
      r1: number): CanvasGradient {
    if (r0 < 0 || r1 < 0) throw domError("IndexSizeError", "a gradient radius is negative");
    return new CanvasGradient(raw.gradient(1, new Float64Array([x0, y0, r0, x1, y1, r1])));
  }

  createConicGradient(startAngle: number, x: number, y: number): CanvasGradient {
    return new CanvasGradient(raw.gradient(2, new Float64Array([startAngle, x, y])));
  }

  /// A pattern over an image, which for a canvas is the canvas as it is now:
  /// drawing into it afterwards changes nothing the pattern shows.
  createPattern(image: CanvasImageSource, repetition: string | null): CanvasPattern | null {
    const mode = REPEAT[repetition === null || repetition === "" ? "repeat" : repetition];
    if (mode === undefined) {
      throw domError("SyntaxError", String(repetition) + " is not a repetition");
    }
    const handle = imageHandle(image);
    if (handle === null) return null;
    return new CanvasPattern(raw.pattern(handle, mode));
  }

  // ---- line styles ------------------------------------------------------

  get lineWidth(): number { return this._lineWidth; }
  set lineWidth(value: number) {
    if (!(value > 0) || !Number.isFinite(value)) return;
    this._lineWidth = value;
    raw.setStroke(this._handle, this._stroke, value);
  }

  get lineCap(): CanvasLineCap { return this._lineCap; }
  set lineCap(value: CanvasLineCap) {
    if (CAP[value] === undefined) return;
    this._lineCap = value;
    raw.setLineStyle(this._handle, CAP[value] ?? 0, JOIN[this._lineJoin] ?? 0, this._miterLimit);
  }

  get lineJoin(): CanvasLineJoin { return this._lineJoin; }
  set lineJoin(value: CanvasLineJoin) {
    if (JOIN[value] === undefined) return;
    this._lineJoin = value;
    raw.setLineStyle(this._handle, CAP[this._lineCap] ?? 0, JOIN[value] ?? 0, this._miterLimit);
  }

  get miterLimit(): number { return this._miterLimit; }
  set miterLimit(value: number) {
    if (!(value > 0) || !Number.isFinite(value)) return;
    this._miterLimit = value;
    raw.setLineStyle(this._handle, CAP[this._lineCap] ?? 0, JOIN[this._lineJoin] ?? 0, value);
  }

  /// The dash pattern, which the standard doubles when it is given an odd
  /// number of segments: `[5]` means five on and five off.
  setLineDash(segments: number[]): void {
    for (const value of segments) {
      // A negative or infinite segment leaves the pattern alone, rather than
      // drawing something the standard does not describe.
      if (!(value >= 0) || !Number.isFinite(value)) return;
    }
    const odd = segments.length % 2 === 1;
    const out = new Float64Array(odd ? segments.length * 2 : segments.length);
    for (let i = 0; i < out.length; i++) out[i] = segments[i % segments.length]!;
    this._dash = out;
    raw.setLineDash(this._handle, out.length > 0 ? out : null, this._dashOffset);
  }

  getLineDash(): number[] {
    const out: number[] = [];
    for (let i = 0; i < this._dash.length; i++) out.push(this._dash[i]!);
    return out;
  }

  get lineDashOffset(): number { return this._dashOffset; }
  set lineDashOffset(value: number) {
    if (!Number.isFinite(value)) return;
    this._dashOffset = value;
    raw.setLineDash(this._handle, this._dash.length > 0 ? this._dash : null, value);
  }

  // ---- text styles ------------------------------------------------------

  get font(): string { return this._font.text; }
  set font(value: string) {
    const parsed = parseFont(value, 10);
    if (parsed === null) return;
    this._font = parsed;
    // The shorthand sets the variant and the stretch it names, and resets
    // the ones it leaves out, which is what a CSS shorthand does.
    this._caps = parsed.smallCaps ? "small-caps" : "normal";
    this._stretch = parsed.stretch as CanvasFontStretch;
    this._applyFont();
    this._textStyle();
  }

  private _applyFont(): void {
    const f = this._font;
    raw.setFont(this._handle, f.families, f.size, STRETCH[this._stretch] ?? 5, f.weight, f.slant);
  }

  /// The six text properties the shaper reads, as one crossing: a page sets
  /// these far more often than it draws.
  private _textStyle(): void {
    const size = this._font.size;
    raw.setTextStyle(this._handle,
      cssLength(this._letterSpacing, size) || 0,
      cssLength(this._wordSpacing, size) || 0,
      this._direction === "rtl" ? 1 : 0,
      this._kerning === "none" ? 0 : 1,
      CAPS[this._caps] ?? 0,
      RENDERING[this._rendering] ?? 0);
  }

  get textAlign(): CanvasTextAlign { return this._align; }
  set textAlign(value: CanvasTextAlign) {
    if (ALIGN[value] === undefined) return;
    this._align = value;
    raw.setTextAlign(this._handle, ALIGN[value] ?? 3, BASELINE[this._baseline] ?? 3);
  }

  get textBaseline(): CanvasTextBaseline { return this._baseline; }
  set textBaseline(value: CanvasTextBaseline) {
    if (BASELINE[value] === undefined) return;
    this._baseline = value;
    raw.setTextAlign(this._handle, ALIGN[this._align] ?? 3, BASELINE[value] ?? 3);
  }

  get letterSpacing(): string { return this._letterSpacing; }
  set letterSpacing(value: string) {
    if (Number.isNaN(cssLength(value, this._font.size))) return;
    this._letterSpacing = value;
    this._textStyle();
  }

  get wordSpacing(): string { return this._wordSpacing; }
  set wordSpacing(value: string) {
    if (Number.isNaN(cssLength(value, this._font.size))) return;
    this._wordSpacing = value;
    this._textStyle();
  }

  get direction(): CanvasDirection { return this._direction; }
  set direction(value: CanvasDirection) {
    if (value !== "ltr" && value !== "rtl" && value !== "inherit") return;
    this._direction = value;
    this._textStyle();
  }

  get fontKerning(): CanvasFontKerning { return this._kerning; }
  set fontKerning(value: CanvasFontKerning) {
    if (value !== "auto" && value !== "normal" && value !== "none") return;
    this._kerning = value;
    this._textStyle();
  }

  get fontVariantCaps(): CanvasFontVariantCaps { return this._caps; }
  set fontVariantCaps(value: CanvasFontVariantCaps) {
    if (CAPS[value] === undefined) return;
    this._caps = value;
    this._textStyle();
  }

  get textRendering(): CanvasTextRendering { return this._rendering; }
  set textRendering(value: CanvasTextRendering) {
    if (RENDERING[value] === undefined) return;
    this._rendering = value;
    this._textStyle();
  }

  /// A property of the face rather than of the drawing, so it goes through
  /// the font match rather than through the shaper.
  get fontStretch(): CanvasFontStretch { return this._stretch; }
  set fontStretch(value: CanvasFontStretch) {
    if (STRETCH[value] === undefined) return;
    this._stretch = value;
    this._applyFont();
  }

  /// `inherit` means the language of the document, which a canvas with no
  /// document takes to be the host's.
  get lang(): string { return this._lang; }
  set lang(value: string) {
    this._lang = value;
    raw.setLang(this._handle, value === "inherit" ? "" : value);
  }

  // ---- compositing, shadows, filters and smoothing -----------------------

  get globalAlpha(): number { return this._alpha; }
  set globalAlpha(value: number) {
    if (value >= 0 && value <= 1) {
      this._alpha = value;
      raw.setAlpha(this._handle, value);
    }
  }

  get globalCompositeOperation(): GlobalCompositeOperation { return this._composite; }
  set globalCompositeOperation(value: GlobalCompositeOperation) {
    const mode = COMPOSITE[value];
    if (mode === undefined) return;
    this._composite = value;
    raw.setComposite(this._handle, mode);
  }

  get shadowColor(): string { return serialiseColour(this._shadowColour); }
  set shadowColor(value: string) {
    const parsed = parseColour(value);
    if (parsed < 0) return;
    this._shadowColour = parsed;
    this._shadow();
  }

  get shadowBlur(): number { return this._shadowBlur; }
  set shadowBlur(value: number) {
    if (!(value >= 0) || !Number.isFinite(value)) return;
    this._shadowBlur = value;
    this._shadow();
  }

  get shadowOffsetX(): number { return this._shadowX; }
  set shadowOffsetX(value: number) {
    if (!Number.isFinite(value)) return;
    this._shadowX = value;
    this._shadow();
  }

  get shadowOffsetY(): number { return this._shadowY; }
  set shadowOffsetY(value: number) {
    if (!Number.isFinite(value)) return;
    this._shadowY = value;
    this._shadow();
  }

  private _shadow(): void {
    raw.setShadow(this._handle, this._shadowColour, this._shadowBlur, this._shadowX,
      this._shadowY);
  }

  get filter(): string { return this._filter; }
  set filter(value: string) {
    const chain = parseFilter(value);
    // What the standard says of a filter it cannot parse: the value is left
    // as it was, which an empty chain from a non-empty string means here.
    if (chain.length === 0 && value.trim().toLowerCase() !== "none") return;
    this._filter = value;
    raw.setFilter(this._handle, chain.length > 0 ? chain : null);
  }

  get imageSmoothingEnabled(): boolean { return this._smoothing; }
  set imageSmoothingEnabled(value: boolean) {
    this._smoothing = value;
    raw.setSmoothing(this._handle, value ? 1 : 0, QUALITY[this._quality] ?? 0);
  }

  get imageSmoothingQuality(): ImageSmoothingQuality { return this._quality; }
  set imageSmoothingQuality(value: ImageSmoothingQuality) {
    const level = QUALITY[value];
    if (level === undefined) return;
    this._quality = value;
    raw.setSmoothing(this._handle, this._smoothing ? 1 : 0, level);
  }

  // ---- state --------------------------------------------------------------

  save(): void { raw.save(this._handle); }
  restore(): void { raw.restore(this._handle); }

  /// Everything back as it started: the pixels, the state and the path.
  reset(): void {
    raw.reset(this._handle);
    this._defaults();
  }

  /// Never, here: the device is the program's own and nothing takes it away.
  isContextLost(): boolean { return false; }

  // ---- the transform ------------------------------------------------------

  scale(x: number, y: number): void {
    if (!Number.isFinite(x) || !Number.isFinite(y)) return;
    raw.scale(this._handle, x, y);
  }

  rotate(angle: number): void {
    if (!Number.isFinite(angle)) return;
    raw.rotate(this._handle, angle);
  }

  translate(x: number, y: number): void {
    if (!Number.isFinite(x) || !Number.isFinite(y)) return;
    raw.translate(this._handle, x, y);
  }

  transform(a: number, b: number, c: number, d: number, e: number, f: number): void {
    if (!Number.isFinite(a) || !Number.isFinite(b) || !Number.isFinite(c)
        || !Number.isFinite(d) || !Number.isFinite(e) || !Number.isFinite(f)) {
      return;
    }
    raw.transform(this._handle, a, b, c, d, e, f);
  }

  getTransform(): DOMMatrix {
    raw.getTransform(this._handle, this._matrix);
    const m = this._matrix;
    return new DOMMatrix([m[0]!, m[1]!, m[2]!, m[3]!, m[4]!, m[5]!]);
  }

  setTransform(a: number, b: number, c: number, d: number, e: number, f: number): void;
  setTransform(transform?: DOMMatrix2DInit): void;
  setTransform(a: number | DOMMatrix2DInit = {}, b: number = 0, c: number = 0, d: number = 1,
      e: number = 0, f: number = 0): void {
    if (typeof a === "number") {
      if (!Number.isFinite(a) || !Number.isFinite(b) || !Number.isFinite(c)
          || !Number.isFinite(d) || !Number.isFinite(e) || !Number.isFinite(f)) {
        return;
      }
      raw.setTransform(this._handle, a, b, c, d, e, f);
      return;
    }
    const m = matrixOf(a);
    if (!finiteMatrix(m)) return;
    raw.setTransform(this._handle, m[0]!, m[1]!, m[2]!, m[3]!, m[4]!, m[5]!);
  }

  resetTransform(): void { raw.resetTransform(this._handle); }

  // ---- rectangles ---------------------------------------------------------

  clearRect(x: number, y: number, width: number, height: number): void {
    raw.clearRect(this._handle, x, y, width, height);
  }

  fillRect(x: number, y: number, width: number, height: number): void {
    raw.fillRect(this._handle, x, y, width, height);
  }

  strokeRect(x: number, y: number, width: number, height: number): void {
    raw.strokeRect(this._handle, x, y, width, height);
  }

  // ---- paths ----------------------------------------------------------------

  beginPath(): void { raw.beginPath(this._handle); }
  closePath(): void { raw.closePath(this._handle, null); }
  moveTo(x: number, y: number): void { raw.moveTo(this._handle, null, x, y); }
  lineTo(x: number, y: number): void { raw.lineTo(this._handle, null, x, y); }

  quadraticCurveTo(cx: number, cy: number, x: number, y: number): void {
    raw.quadTo(this._handle, null, cx, cy, x, y);
  }

  bezierCurveTo(c1x: number, c1y: number, c2x: number, c2y: number, x: number, y: number): void {
    raw.cubicTo(this._handle, null, c1x, c1y, c2x, c2y, x, y);
  }

  arcTo(x1: number, y1: number, x2: number, y2: number, radius: number): void {
    if (radius < 0) throw domError("IndexSizeError", "an arcTo radius is negative");
    raw.arcTo(this._handle, null, x1, y1, x2, y2, radius);
  }

  rect(x: number, y: number, width: number, height: number): void {
    raw.pathRect(this._handle, null, x, y, width, height);
  }

  roundRect(x: number, y: number, width: number, height: number,
      radii: number | DOMPointInit | (number | DOMPointInit)[] = 0): void {
    const resolved = radiiOf(radii);
    if (resolved === null) return;
    raw.pathRoundRect(this._handle, null, x, y, width, height, resolved);
  }

  arc(x: number, y: number, radius: number, start: number, end: number,
      counterclockwise: boolean = false): void {
    if (radius < 0) throw domError("IndexSizeError", "an arc radius is negative");
    raw.arc(this._handle, null, x, y, radius, start, end, counterclockwise);
  }

  ellipse(x: number, y: number, radiusX: number, radiusY: number, rotation: number,
      start: number, end: number, counterclockwise: boolean = false): void {
    if (radiusX < 0 || radiusY < 0) throw domError("IndexSizeError", "an ellipse radius is negative");
    raw.ellipse(this._handle, null, x, y, radiusX, radiusY, rotation, start, end,
      counterclockwise);
  }

  fill(path: Path2D, fillRule?: CanvasFillRule): void;
  fill(fillRule?: CanvasFillRule): void;
  fill(pathOrRule?: Path2D | CanvasFillRule, rule?: CanvasFillRule): void {
    if (pathOrRule instanceof Path2D) {
      raw.fillPath(this._handle, pathOrRule._handle, rule === "evenodd");
    } else {
      raw.fillPath(this._handle, null, pathOrRule === "evenodd");
    }
  }

  stroke(path?: Path2D): void {
    raw.strokePath(this._handle, path === undefined ? null : path._handle);
  }

  clip(path: Path2D, fillRule?: CanvasFillRule): void;
  clip(fillRule?: CanvasFillRule): void;
  clip(pathOrRule?: Path2D | CanvasFillRule, rule?: CanvasFillRule): void {
    if (pathOrRule instanceof Path2D) {
      raw.clipPath(this._handle, pathOrRule._handle, rule === "evenodd");
    } else {
      raw.clipPath(this._handle, null, pathOrRule === "evenodd");
    }
  }

  isPointInPath(path: Path2D, x: number, y: number, fillRule?: CanvasFillRule): boolean;
  isPointInPath(x: number, y: number, fillRule?: CanvasFillRule): boolean;
  isPointInPath(pathOrX: Path2D | number, xOrY: number, yOrRule?: number | CanvasFillRule,
      rule?: CanvasFillRule): boolean {
    if (pathOrX instanceof Path2D) {
      const y = typeof yOrRule === "number" ? yOrRule : 0;
      return raw.pointInPath(this._handle, pathOrX._handle, xOrY, y, rule === "evenodd") !== 0;
    }
    return raw.pointInPath(this._handle, null, pathOrX, xOrY, yOrRule === "evenodd") !== 0;
  }

  isPointInStroke(path: Path2D, x: number, y: number): boolean;
  isPointInStroke(x: number, y: number): boolean;
  isPointInStroke(pathOrX: Path2D | number, xOrY: number, y?: number): boolean {
    if (pathOrX instanceof Path2D) {
      return raw.pointInStroke(this._handle, pathOrX._handle, xOrY, y ?? 0) !== 0;
    }
    return raw.pointInStroke(this._handle, null, pathOrX, xOrY) !== 0;
  }

  /// Nothing to draw, ever: the ring is drawn round an element that has the
  /// focus and is a child of the canvas, and a canvas here has no children.
  /// The parameter is `never` because there is no element a program here
  /// could pass.
  drawFocusIfNeeded(element: never): void;
  drawFocusIfNeeded(path: Path2D, element: never): void;
  drawFocusIfNeeded(_pathOrElement: Path2D, _element?: never): void {}

  // ---- text -----------------------------------------------------------------

  fillText(text: string, x: number, y: number, maxWidth?: number): void {
    if (!Number.isFinite(x) || !Number.isFinite(y)) return;
    raw.fillText(this._handle, text, x, y, maxWidth ?? Number.NaN);
  }

  strokeText(text: string, x: number, y: number, maxWidth?: number): void {
    if (!Number.isFinite(x) || !Number.isFinite(y)) return;
    raw.strokeText(this._handle, text, x, y, maxWidth ?? Number.NaN);
  }

  measureText(text: string): TextMetrics {
    raw.textMetrics(this._handle, text, this._metrics);
    // A copy, because the next call writes the same array and a program may
    // keep what it measured.
    return new TextMetrics(this._metrics.slice());
  }

  // ---- images and their pixels --------------------------------------------

  drawImage(image: CanvasImageSource, dx: number, dy: number): void;
  drawImage(image: CanvasImageSource, dx: number, dy: number, dw: number, dh: number): void;
  drawImage(image: CanvasImageSource, sx: number, sy: number, sw: number, sh: number,
      dx: number, dy: number, dw: number, dh: number): void;
  drawImage(image: CanvasImageSource, a: number, b: number, c?: number, d?: number,
      e?: number, f?: number, g?: number, h?: number): void {
    // A bitmap at a point, which is how a sprite is drawn: the source is the
    // whole image at its own size, so there is nothing to clip, flip or
    // scale, and the two coordinates are the only numbers that can be
    // anything but finite.
    if (c === undefined && image instanceof ImageBitmap) {
      const bitmap = image._live();
      const imageWidth = image.width, imageHeight = image.height;
      if (imageWidth === 0 || imageHeight === 0) return;
      if (!Number.isFinite(a) || !Number.isFinite(b)) return;
      raw.drawImage(this._handle, bitmap, 0, 0, imageWidth, imageHeight,
          a, b, imageWidth, imageHeight);
      return;
    }
    // A frame's picture is made once, and a closed frame is refused before
    // its size, which reads as nought, is asked: Chrome throws where it
    // would otherwise draw nothing.
    let picture: SkiaValue | null = null;
    if (!(image instanceof ImageBitmap) && !(image instanceof OffscreenCanvas)) {
      picture = image._canvasImage();
      if (picture === null) {
        throw domError("InvalidStateError",
          `Failed to execute 'drawImage' on '${this._interfaceName()}': The VideoFrame has been closed`);
      }
    }
    const width = sourceWidth(image), height = sourceHeight(image);
    let sx = 0, sy = 0, sw = width, sh = height;
    let dx = a, dy = b, dw = c ?? width, dh = d ?? height;
    if (e !== undefined) {
      sx = a; sy = b; sw = c ?? 0; sh = d ?? 0;
      dx = e; dy = f ?? 0; dw = g ?? 0; dh = h ?? 0;
    }
    if (!Number.isFinite(sx) || !Number.isFinite(sy) || !Number.isFinite(sw)
        || !Number.isFinite(sh) || !Number.isFinite(dx) || !Number.isFinite(dy)
        || !Number.isFinite(dw) || !Number.isFinite(dh)) {
      return;
    }
    // A negative size is the same rectangle measured the other way.
    if (sw < 0) { sx += sw; sw = -sw; }
    if (sh < 0) { sy += sh; sh = -sh; }
    if (dw < 0) { dx += dw; dw = -dw; }
    if (dh < 0) { dy += dh; dh = -dh; }
    if (sw === 0 || sh === 0 || dw === 0 || dh === 0) return;
    // A source rectangle reaching past the image is clipped to it, and the
    // destination shrinks in proportion, which is the standard's rule and
    // what keeps the edge pixels from being stretched over the gap.
    const scaleX = dw / sw, scaleY = dh / sh;
    if (sx < 0) { dx -= sx * scaleX; dw += sx * scaleX; sw += sx; sx = 0; }
    if (sy < 0) { dy -= sy * scaleY; dh += sy * scaleY; sh += sy; sy = 0; }
    if (sx + sw > width) { const cut = sx + sw - width; sw -= cut; dw -= cut * scaleX; }
    if (sy + sh > height) { const cut = sy + sh - height; sh -= cut; dh -= cut * scaleY; }
    if (sw <= 0 || sh <= 0) return;
    if (image instanceof OffscreenCanvas) {
      // A WebGPU canvas is its texture, drawn where it is on the device the
      // two share; a 2D one is its surface, snapshotted once until it
      // changes.
      if (image._isWebGPU()) {
        const texture = image._image();
        if (texture !== null) raw.drawImage(this._handle, texture, sx, sy, sw, sh, dx, dy, dw, dh);
        return;
      }
      const from = image._surfaceOrNull();
      if (from === null) return;
      raw.drawCanvas(this._handle, from, sx, sy, sw, sh, dx, dy, dw, dh);
      return;
    }
    const handle = picture ?? (image instanceof ImageBitmap ? image._live() : frameImage(image));
    raw.drawImage(this._handle, handle, sx, sy, sw, sh, dx, dy, dw, dh);
  }

  createImageData(sw: number, sh: number, settings?: ImageDataSettings): ImageData;
  createImageData(imageData: ImageData): ImageData;
  createImageData(widthOrData: number | ImageData, height?: number,
      settings?: ImageDataSettings): ImageData {
    if (typeof widthOrData === "number") {
      const w = Math.abs(Math.trunc(widthOrData)), h = Math.abs(Math.trunc(height ?? 0));
      if (w === 0 || h === 0) throw domError("IndexSizeError", "an ImageData has a positive size");
      const resolved: ImageDataSettings = {
        colorSpace: settings?.colorSpace ?? this._settings.colorSpace ?? "srgb",
        pixelFormat: settings?.pixelFormat ?? (this._settings.colorType === "float16" ? "rgba-float16" : "rgba-unorm8"),
      };
      return new ImageData(w, h, resolved);
    }
    return new ImageData(widthOrData.width, widthOrData.height, {
      colorSpace: widthOrData.colorSpace,
      pixelFormat: widthOrData.pixelFormat,
    });
  }

  /// The pixels under a rectangle, which waits for the device.
  ///
  /// The standard makes this synchronous and Dawn cannot map a buffer
  /// synchronously, so the runtime queues the read and pumps until it lands.
  /// A frame loop that calls this stalls, in a browser as much as here; a
  /// context made with `willReadFrequently` keeps its pixels in memory and
  /// reads them where they are.
  getImageData(sx: number, sy: number, sw: number, sh: number,
      settings?: ImageDataSettings): ImageData {
    sx = Math.trunc(sx); sy = Math.trunc(sy); sw = Math.trunc(sw); sh = Math.trunc(sh);
    if (sw === 0 || sh === 0) throw domError("IndexSizeError", "that rectangle is empty");
    const width = Math.abs(sw), height = Math.abs(sh);
    const resolved: ImageDataSettings = {
      colorSpace: settings?.colorSpace ?? this._settings.colorSpace ?? "srgb",
      pixelFormat: settings?.pixelFormat ?? (this._settings.colorType === "float16" ? "rgba-float16" : "rgba-unorm8"),
    };
    const data = new ImageData(width, height, resolved);
    const x = sw < 0 ? sx + sw : sx;
    const y = sh < 0 ? sy + sh : sy;
    const p3 = data.colorSpace === "display-p3" ? 1 : 0;
    const ok = data.data instanceof Float16Array
      ? raw.readPixelsF16(this._handle, x, y, width, height, data.data, p3)
      : raw.readPixels(this._handle, x, y, width, height, data.data, p3);
    if (ok === 0) {
      throw domError("OperationError", "the device could not read those pixels back");
    }
    return data;
  }

  putImageData(imageData: ImageData, dx: number, dy: number): void;
  putImageData(imageData: ImageData, dx: number, dy: number, dirtyX: number, dirtyY: number,
      dirtyWidth: number, dirtyHeight: number): void;
  putImageData(data: ImageData, dx: number, dy: number, dirtyX: number = 0, dirtyY: number = 0,
      dirtyWidth: number = data.width, dirtyHeight: number = data.height): void {
    dx = Math.trunc(dx); dy = Math.trunc(dy);
    let x = Math.trunc(dirtyX), y = Math.trunc(dirtyY);
    let w = Math.trunc(dirtyWidth), h = Math.trunc(dirtyHeight);
    if (w < 0) { x += w; w = -w; }
    if (h < 0) { y += h; h = -h; }
    if (x < 0) { w += x; x = 0; }
    if (y < 0) { h += y; y = 0; }
    if (x + w > data.width) w = data.width - x;
    if (y + h > data.height) h = data.height - y;
    if (w <= 0 || h <= 0) return;
    const image = imageDataHandle(data);
    raw.putPixels(this._handle, image, dx, dy, x, y, w, h);
  }

  // Beyond the standard, and named so: these are one call where the path
  // members are four, and a frame that draws thousands of them notices.
  fillCircle(x: number, y: number, radius: number): void {
    raw.fillCircle(this._handle, x, y, radius);
  }

  fillRoundRect(x: number, y: number, width: number, height: number, radius: number): void {
    raw.fillRoundRect(this._handle, x, y, width, height, radius);
  }
}

/// A window's 2D context. `canvas` is the surface the window draws through,
/// which is what stands where a page has its `<canvas>` element.
export class CanvasRenderingContext2D extends CanvasContextState {
  private readonly _canvas: CanvasSurface;

  constructor(handle: SkiaValue, canvas: CanvasSurface) {
    super(handle, settledSettings(null));
    this._canvas = canvas;
  }

  get canvas(): CanvasSurface { return this._canvas; }

  _interfaceName(): string { return "CanvasRenderingContext2D"; }
}

/// The 2D context of an `OffscreenCanvas`.
export class OffscreenCanvasRenderingContext2D extends CanvasContextState {
  private readonly _canvas: OffscreenCanvas;

  constructor(handle: SkiaValue, canvas: OffscreenCanvas,
      settings: CanvasRenderingContext2DSettings) {
    super(handle, settings);
    this._canvas = canvas;
  }

  get canvas(): OffscreenCanvas { return this._canvas; }

  _interfaceName(): string { return "OffscreenCanvasRenderingContext2D"; }
}

/// A frame of video as a canvas draws it, which is what `VideoFrame` is to
/// this package: the picture at the size it is shown, turned and mirrored
/// as the frame says, and null once the frame is closed. Named by what it
/// does, so that drawing one does not make every canvas import the codecs.
export interface CanvasVideoFrame {
  _canvasImage(): SkiaValue | null;
  _canvasWidth(): number;
  _canvasHeight(): number;
}

/// What `drawImage` and `createPattern` take: a decoded image, another
/// canvas as it is at the moment of the call, or a frame of video.
export type CanvasImageSource = ImageBitmap | OffscreenCanvas | CanvasVideoFrame;

function sourceWidth(image: CanvasImageSource): number {
  if (image instanceof OffscreenCanvas) {
    if (image.width === 0) throw domError("InvalidStateError", "that canvas has no width");
    return image.width;
  }
  if (!(image instanceof ImageBitmap)) return image._canvasWidth();
  return image._live() === null ? 0 : image.width;
}

function sourceHeight(image: CanvasImageSource): number {
  if (image instanceof OffscreenCanvas) {
    if (image.height === 0) throw domError("InvalidStateError", "that canvas has no height");
    return image.height;
  }
  if (!(image instanceof ImageBitmap)) return image._canvasHeight();
  return image.height;
}

/// An image handle for a source, a canvas's being what it holds now. Null
/// for a canvas with no context, which is a transparent picture.
function imageHandle(image: CanvasImageSource): SkiaValue | null {
  if (image instanceof OffscreenCanvas) return image._image();
  if (image instanceof ImageBitmap) return image._live();
  return frameImage(image);
}

/// A frame's picture, which a closed frame has none of.
function frameImage(frame: CanvasVideoFrame): SkiaValue {
  const handle = frame._canvasImage();
  if (handle === null) throw domError("InvalidStateError", "The VideoFrame has been closed");
  return handle;
}

/// The texel layout `imageRead` answers for each format a copy writes, and
/// the bytes in one texel. The four formats with no layout of Skia's own are
/// read as four floats and narrowed by `narrowTexels`.
const COPY_LAYOUTS: Record<string, number[]> = {
  "rgba8unorm": [0, 4], "rgba8unorm-srgb": [0, 4], "bgra8unorm": [1, 4],
  "bgra8unorm-srgb": [1, 4], "rgba16float": [2, 8], "rgba32float": [3, 16],
  "r8unorm": [4, 1], "rg8unorm": [5, 2], "rgb10a2unorm": [6, 4],
};

/// Four floats a texel narrowed to the one or two channels, in 16 or 32
/// bits, that `r16float`, `rg16float`, `r32float` and `rg32float` hold.
function narrowTexels(rgba: Uint8Array, format: string, count: number): Uint8Array {
  const floats = new Float32Array(rgba.buffer, rgba.byteOffset, count * 4);
  const channels = format.startsWith("rg") ? 2 : 1;
  if (format.endsWith("32float")) {
    const out = new Float32Array(count * channels);
    for (let i = 0; i < count; i++) {
      for (let c = 0; c < channels; c++) out[i * channels + c] = floats[i * 4 + c]!;
    }
    return new Uint8Array(out.buffer);
  }
  const out = new Float16Array(count * channels);
  for (let i = 0; i < count; i++) {
    for (let c = 0; c < channels; c++) out[i * channels + c] = floats[i * 4 + c]!;
  }
  return new Uint8Array(out.buffer);
}

/// `copyExternalImageToTexture` for any image the 2D context has.
///
/// Copies a Skia image handle directly into a WebGPU texture (or via readback
/// for formats Skia Graphite does not render to directly). Used by ImageBitmap,
/// ImageData, OffscreenCanvas, and VideoFrame.
export function _copySkiaImageToTexture(handle: SkiaValue, queue: GPUQueue, copy: GPUExternalImageCopy): void {
  copyImage(handle, queue, copy);
}

/// On the destination's own device Skia draws the image into the texture,
/// which is one pass on the GPU and nothing through memory. Where it cannot,
/// a texture on a device no canvas draws on or a format Skia does not render
/// to, the pixels are read in the destination's own texel layout and written
/// with `writeTexture`, which is the same bytes by a slower road.
function copyImage(handle: SkiaValue, queue: GPUQueue, copy: GPUExternalImageCopy): void {
  const texture = copy.texture;
  const flip = copy.flipY ? 1 : 0;
  const premultiply = copy.premultipliedAlpha ? 1 : 0;
  const p3 = copy.displayP3 ? 1 : 0;
  if (copy.mipLevel === 0 && copy.z === 0
      && raw.copyToTexture(handle, texture._handle, copy.sourceX, copy.sourceY, copy.width,
        copy.height, copy.x, copy.y, flip, premultiply, p3) !== 0) {
    return;
  }
  const format = texture.format;
  const layout = COPY_LAYOUTS[format];
  let bytes: Uint8Array;
  let texel: number;
  if (layout !== undefined) {
    bytes = raw.imageRead(handle, copy.sourceX, copy.sourceY, copy.width, copy.height,
      layout[0]!, premultiply, flip, p3);
    texel = layout[1]!;
  } else {
    const rgba = raw.imageRead(handle, copy.sourceX, copy.sourceY, copy.width, copy.height,
      3, premultiply, flip, p3);
    bytes = narrowTexels(rgba, format, copy.width * copy.height);
    texel = (format.startsWith("rg") ? 2 : 1) * (format.endsWith("32float") ? 4 : 2);
  }
  queue.writeTexture({ texture, mipLevel: copy.mipLevel, origin: { x: copy.x, y: copy.y, z: copy.z } },
    bytes, { bytesPerRow: copy.width * texel, rowsPerImage: copy.height },
    [copy.width, copy.height, 1]);
}

/// What the standard's `TextMetrics` carries, filled by one call rather than
/// by twelve: the shim writes the numbers into this array and the getters
/// read them, so asking for every one of them costs one crossing.
export class TextMetrics {
  constructor(private readonly _m: Float64Array) {}
  get width(): number { return this._m[0]!; }
  get actualBoundingBoxLeft(): number { return this._m[1]!; }
  get actualBoundingBoxRight(): number { return this._m[2]!; }
  get fontBoundingBoxAscent(): number { return this._m[3]!; }
  get fontBoundingBoxDescent(): number { return this._m[4]!; }
  get actualBoundingBoxAscent(): number { return this._m[5]!; }
  get actualBoundingBoxDescent(): number { return this._m[6]!; }
  get emHeightAscent(): number { return this._m[7]!; }
  get emHeightDescent(): number { return this._m[8]!; }
  get hangingBaseline(): number { return this._m[9]!; }
  get alphabeticBaseline(): number { return this._m[10]!; }
  get ideographicBaseline(): number { return this._m[11]!; }
}

export type CanvasFillRule = "nonzero" | "evenodd";
export type CanvasLineCap = "butt" | "round" | "square";
export type CanvasLineJoin = "round" | "bevel" | "miter";
export type CanvasTextAlign = "start" | "end" | "left" | "right" | "center";
export type CanvasTextBaseline = "top" | "hanging" | "middle" | "alphabetic"
  | "ideographic" | "bottom";

/// A path a program builds and keeps, which every path member also accepts
/// in place of the context's own. From nothing, from SVG path data, or as a
/// copy of another.
export class Path2D {
  readonly _handle: SkiaValue;

  constructor(path?: Path2D | string) {
    if (path === undefined) this._handle = raw.path();
    else if (typeof path === "string") this._handle = raw.pathFrom(path, null);
    else this._handle = raw.pathFrom(null, path._handle);
  }

  addPath(path: Path2D, transform?: DOMMatrix2DInit): void {
    raw.addPath(null, this._handle, path._handle,
      transform === undefined ? null : matrixOf(transform));
  }

  closePath(): void { raw.closePath(null, this._handle); }
  moveTo(x: number, y: number): void { raw.moveTo(null, this._handle, x, y); }
  lineTo(x: number, y: number): void { raw.lineTo(null, this._handle, x, y); }
  quadraticCurveTo(cx: number, cy: number, x: number, y: number): void {
    raw.quadTo(null, this._handle, cx, cy, x, y);
  }
  bezierCurveTo(c1x: number, c1y: number, c2x: number, c2y: number, x: number, y: number): void {
    raw.cubicTo(null, this._handle, c1x, c1y, c2x, c2y, x, y);
  }
  arcTo(x1: number, y1: number, x2: number, y2: number, radius: number): void {
    if (radius < 0) throw domError("IndexSizeError", "an arcTo radius is negative");
    raw.arcTo(null, this._handle, x1, y1, x2, y2, radius);
  }
  rect(x: number, y: number, width: number, height: number): void {
    raw.pathRect(null, this._handle, x, y, width, height);
  }
  roundRect(x: number, y: number, width: number, height: number,
      radii: number | DOMPointInit | (number | DOMPointInit)[] = 0): void {
    const resolved = radiiOf(radii);
    if (resolved === null) return;
    raw.pathRoundRect(null, this._handle, x, y, width, height, resolved);
  }
  arc(x: number, y: number, radius: number, start: number, end: number,
      counterclockwise: boolean = false): void {
    if (radius < 0) throw domError("IndexSizeError", "an arc radius is negative");
    raw.arc(null, this._handle, x, y, radius, start, end, counterclockwise);
  }
  ellipse(x: number, y: number, radiusX: number, radiusY: number, rotation: number,
      start: number, end: number, counterclockwise: boolean = false): void {
    if (radiusX < 0 || radiusY < 0) throw domError("IndexSizeError", "an ellipse radius is negative");
    raw.ellipse(null, this._handle, x, y, radiusX, radiusY, rotation, start, end,
      counterclockwise);
  }
}

/// A gradient, which the standard lets a program keep and go on adding
/// stops to after it has drawn with it: the shader is built on use and
/// thrown away again by every `addColorStop`.
export class CanvasGradient {
  constructor(readonly _handle: SkiaValue) {}

  addColorStop(offset: number, color: string): void {
    if (!(offset >= 0) || !(offset <= 1)) {
      throw domError("IndexSizeError", "a colour stop sits between 0 and 1");
    }
    const parsed = parseColour(color);
    if (parsed < 0) throw domError("SyntaxError", color + " is not a colour");
    raw.addStop(this._handle, offset, parsed);
  }
}

/// An image repeated across whatever it fills.
export class CanvasPattern {
  constructor(readonly _handle: SkiaValue) {}

  /// The pattern's own space onto the canvas's, before the canvas's
  /// transform applies.
  setTransform(transform: DOMMatrix2DInit = {}): void {
    const m = matrixOf(transform);
    if (!finiteMatrix(m)) return;
    raw.patternTransform(this._handle, m);
  }
}

/// A decoded image, which `drawImage` draws and `createPattern` repeats.
export class ImageBitmap {
  private _handle: SkiaValue | null;
  private _width: number;
  private _height: number;

  constructor(handle: SkiaValue) {
    this._handle = handle;
    this._width = raw.imageWidth(handle);
    this._height = raw.imageHeight(handle);
  }

  get width(): number { return this._width; }
  get height(): number { return this._height; }

  /// The pixels let go now rather than when the last reference goes, and
  /// the bitmap is detached: its size reads as nought and drawing it is an
  /// `InvalidStateError`, which is what the standard makes of a closed one.
  close(): void {
    this._handle = null;
    this._width = 0;
    this._height = 0;
  }

  _live(): SkiaValue {
    const handle = this._handle;
    if (handle === null) throw domError("InvalidStateError", "that ImageBitmap is closed");
    return handle;
  }

  /// The pixels, or null once closed, for a reader with its own words for a
  /// closed bitmap.
  _handleOrNull(): SkiaValue | null { return this._handle; }

  _externalWidth(): number { return this.width; }
  _externalHeight(): number { return this.height; }

  _copyExternalImage(queue: GPUQueue, copy: GPUExternalImageCopy): void {
    copyImage(this._live(), queue, copy);
  }
}

export interface ImageDataSettings {
  colorSpace?: PredefinedColorSpace;
  pixelFormat?: ImageDataPixelFormat;
}

export type ImageDataPixelFormat = "rgba-unorm8" | "rgba-float16";
export type ImageDataArray = Uint8ClampedArray | Float16Array;

function resolveColorSpace(space: PredefinedColorSpace | undefined): PredefinedColorSpace {
  const s = space ?? "srgb";
  if (s !== "srgb" && s !== "display-p3") {
    throw new TypeError("Unknown ImageData colorSpace '" + String(s) + "'");
  }
  return s;
}

function resolvePixelFormat(format: ImageDataPixelFormat | undefined): ImageDataPixelFormat {
  const f = format ?? "rgba-unorm8";
  if (f !== "rgba-unorm8" && f !== "rgba-float16") {
    throw new TypeError("Unknown ImageData pixelFormat '" + String(f) + "'");
  }
  return f;
}

function imageDataHandle(data: ImageData): SkiaValue {
  const p3 = data.colorSpace === "display-p3" ? 1 : 0;
  if (data.data instanceof Float16Array) {
    return raw.imagePixelsF16(data.data, data.width, data.height, p3);
  }
  return raw.imagePixelsCs(data.data, data.width, data.height, p3);
}

/// Pixels a program owns, in the standard's order and unpremultiplied
/// (`rgba-unorm8` over `Uint8ClampedArray` or `rgba-float16` over `Float16Array`,
/// in `srgb` or `display-p3`).
export class ImageData {
  readonly data: ImageDataArray;
  readonly width: number;
  readonly height: number;
  readonly pixelFormat: ImageDataPixelFormat;
  readonly colorSpace: PredefinedColorSpace;

  constructor(sw: number, sh: number, settings?: ImageDataSettings);
  constructor(data: ImageDataArray, sw: number, sh?: number, settings?: ImageDataSettings);
  constructor(widthOrData: number | ImageDataArray, widthOrHeight: number,
      heightOrSettings?: number | ImageDataSettings, settings?: ImageDataSettings) {
    if (typeof widthOrData === "number") {
      const given = typeof heightOrSettings === "number" ? undefined : heightOrSettings;
      this.colorSpace = resolveColorSpace(given?.colorSpace);
      this.pixelFormat = resolvePixelFormat(given?.pixelFormat);
      const w = Math.trunc(widthOrData), h = Math.trunc(widthOrHeight);
      if (w <= 0 || h <= 0) throw domError("IndexSizeError", "an ImageData has a positive size");
      this.width = w;
      this.height = h;
      this.data = this.pixelFormat === "rgba-float16"
        ? new Float16Array(w * h * 4)
        : new Uint8ClampedArray(w * h * 4);
      return;
    }
    const givenSettings = typeof heightOrSettings === "number" ? settings : heightOrSettings;
    this.colorSpace = resolveColorSpace(givenSettings?.colorSpace);
    const isF16 = widthOrData instanceof Float16Array;
    const expectedFmt: ImageDataPixelFormat = isF16 ? "rgba-float16" : "rgba-unorm8";
    if (givenSettings?.pixelFormat !== undefined && givenSettings.pixelFormat !== expectedFmt) {
      throw domError("InvalidStateError",
        "ImageData pixelFormat does not match the provided typed array");
    }
    this.pixelFormat = expectedFmt;
    const w = Math.trunc(widthOrHeight);
    if (w <= 0) throw domError("IndexSizeError", "an ImageData has a positive width");
    if (widthOrData.length === 0 || widthOrData.length % 4 !== 0) {
      throw domError("InvalidStateError", "those bytes are not whole pixels");
    }
    const givenH = typeof heightOrSettings === "number" ? heightOrSettings : undefined;
    const rows = givenH === undefined ? widthOrData.length / 4 / w : Math.trunc(givenH);
    if (!Number.isInteger(rows) || rows <= 0 || widthOrData.length !== w * rows * 4) {
      throw domError("IndexSizeError", "those bytes do not fill that rectangle");
    }
    this.width = w;
    this.height = rows;
    this.data = widthOrData;
  }

  _externalWidth(): number { return this.width; }
  _externalHeight(): number { return this.height; }

  _copyExternalImage(queue: GPUQueue, copy: GPUExternalImageCopy): void {
    copyImage(imageDataHandle(this), queue, copy);
  }
}

export type ImageOrientation = "from-image" | "flipY";
export type PremultiplyAlpha = "none" | "premultiply" | "default";
export type ColorSpaceConversion = "none" | "default";
export type ResizeQuality = "pixelated" | "low" | "medium" | "high";

export interface ImageBitmapOptions {
  imageOrientation?: ImageOrientation;
  premultiplyAlpha?: PremultiplyAlpha;
  colorSpaceConversion?: ColorSpaceConversion;
  resizeWidth?: number;
  resizeHeight?: number;
  resizeQuality?: ResizeQuality;
}

export type ImageBitmapSource = CanvasImageSource | Blob | ImageData;

const RESIZE: Record<string, number> = { pixelated: 0, low: 1, medium: 2, high: 3 };

/// A decoded image, from the bytes of a file, from pixels a program made, or
/// from another image or canvas, cropped, resized and flipped as the options
/// say. PNG, JPEG and WebP are what this build decodes.
export async function createImageBitmap(image: ImageBitmapSource,
    options?: ImageBitmapOptions): Promise<ImageBitmap>;
export async function createImageBitmap(image: ImageBitmapSource, sx: number, sy: number,
    sw: number, sh: number, options?: ImageBitmapOptions): Promise<ImageBitmap>;
export async function createImageBitmap(image: ImageBitmapSource,
    sxOrOptions?: number | ImageBitmapOptions, sy?: number, sw?: number, sh?: number,
    options?: ImageBitmapOptions): Promise<ImageBitmap> {
  let handle: SkiaValue;
  if (image instanceof ImageData) {
    handle = imageDataHandle(image);
  } else if (image instanceof ImageBitmap) {
    handle = image._live();
  } else if (image instanceof OffscreenCanvas) {
    if (image.width === 0 || image.height === 0) {
      throw domError("InvalidStateError", "that canvas has no pixels");
    }
    handle = image._imageOrTransparent();
  } else if (image instanceof Blob) {
    handle = raw.image(await image.bytes());
  } else {
    const frame = image._canvasImage();
    if (frame === null) {
      throw domError("InvalidStateError",
        "Failed to execute 'createImageBitmap' on 'Window': The image source is not usable.");
    }
    handle = frame;
  }
  const width = raw.imageWidth(handle), height = raw.imageHeight(handle);
  let cropX = 0, cropY = 0, cropW = width, cropH = height;
  let settings = options;
  if (typeof sxOrOptions === "number") {
    if (sw === 0 || sh === 0) throw new RangeError("a crop of no width or height");
    cropX = sxOrOptions; cropY = sy ?? 0; cropW = sw ?? 0; cropH = sh ?? 0;
    if (cropW < 0) { cropX += cropW; cropW = -cropW; }
    if (cropH < 0) { cropY += cropH; cropH = -cropH; }
  } else {
    settings = sxOrOptions;
  }
  if (settings?.resizeWidth === 0 || settings?.resizeHeight === 0) {
    throw domError("InvalidStateError", "a resize to no width or height");
  }
  // One of the two sizes given keeps the crop's proportions for the other.
  let outW = settings?.resizeWidth ?? 0, outH = settings?.resizeHeight ?? 0;
  if (outW === 0 && outH === 0) { outW = cropW; outH = cropH; }
  else if (outW === 0) outW = Math.ceil(cropW * outH / cropH);
  else if (outH === 0) outH = Math.ceil(cropH * outW / cropW);
  const flip = settings?.imageOrientation === "flipY";
  const premultiply = settings?.premultiplyAlpha === "none" ? 0 : 1;
  const untouched = cropX === 0 && cropY === 0 && cropW === width && cropH === height
    && outW === width && outH === height && !flip && premultiply === 1;
  if (untouched) return new ImageBitmap(handle);
  const derived = raw.imageDerive(raw.sharedContext(), handle,
    new Float64Array([cropX, cropY, cropW, cropH]), outW, outH, flip ? 1 : 0,
    RESIZE[settings?.resizeQuality ?? "low"] ?? 1, premultiply);
  return new ImageBitmap(derived);
}

/// The CSS filter functions, as the five numbers each that cross to the
/// shim: a kind and up to four arguments. `none` and anything unparseable
/// answer an empty list, which is what the standard says of a filter it
/// cannot read.
///
/// The grammar is read here rather than in C++ because the colour and the
/// font grammars are read here, and because what should cross a boundary
/// twenty thousand times a frame is numbers.
function parseFilter(value: string): Float64Array {
  const text = value.trim().toLowerCase();
  if (text === "" || text === "none") return EMPTY_FILTER;
  const out: number[] = [];
  let at = 0;
  while (at < text.length) {
    const open = text.indexOf("(", at);
    if (open < 0) break;
    // A drop shadow's colour may be a function of its own, so the argument
    // list ends at the bracket that closes this one.
    let depth = 0, close = -1;
    for (let i = open; i < text.length; i++) {
      const c = text.charCodeAt(i);
      if (c === 40) depth++;
      else if (c === 41 && --depth === 0) { close = i; break; }
    }
    if (close < 0) return EMPTY_FILTER;
    const name = text.slice(at, open).trim();
    const args = text.slice(open + 1, close).trim();
    const kind = FILTERS[name];
    if (kind === undefined) return EMPTY_FILTER;
    if (kind === 3) {
      // drop-shadow takes two lengths, an optional third, and a colour.
      const parts = args.split(" ").filter(p => p !== "");
      const dx = length(parts[0] ?? "0");
      const dy = length(parts[1] ?? "0");
      const blurGiven = parts.length > 2 && !Number.isNaN(Number.parseFloat(parts[2]!));
      const blur = blurGiven ? length(parts[2]!) : 0;
      const colourText = parts.slice(blurGiven ? 3 : 2).join(" ");
      const tint = colourText === "" ? 0xff000000 : parseColour(colourText);
      out.push(3, dx, dy, blur / 2, tint < 0 ? 0xff000000 : tint);
    } else if (kind === 0) {
      out.push(0, length(args), 0, 0, 0);
    } else if (kind === 5) {
      out.push(5, angle(args), 0, 0, 0);
    } else {
      out.push(kind, amount(args, kind), 0, 0, 0);
    }
    at = close + 1;
  }
  if (out.length === 0) return EMPTY_FILTER;
  return new Float64Array(out);
}

const EMPTY_FILTER = new Float64Array(0);

const FILTERS: Record<string, number> = {
  blur: 0, brightness: 1, contrast: 2, "drop-shadow": 3, grayscale: 4,
  "hue-rotate": 5, invert: 6, opacity: 7, saturate: 8, sepia: 9,
};

/// A CSS length in pixels. Only `px` has a meaning on a canvas, there being
/// no element to inherit a font size from, so a bare number is pixels too.
function length(text: string): number {
  const n = Number.parseFloat(text);
  return Number.isFinite(n) ? n : 0;
}

/// A CSS angle, in radians. The four units the grammar has, because
/// `hue-rotate(0.5turn)` is as ordinary as `hue-rotate(180deg)`.
function angle(text: string): number {
  const n = Number.parseFloat(text);
  if (!Number.isFinite(n)) return 0;
  if (text.endsWith("rad") && !text.endsWith("grad")) return n;
  if (text.endsWith("grad")) return n * Math.PI / 200;
  if (text.endsWith("turn")) return n * Math.PI * 2;
  return n * Math.PI / 180;
}

/// A number or a percentage. An argument the standard lets a program leave
/// out means full effect, which is one for every function that takes one.
/// The four that interpolate towards a fixed result clamp there; the three
/// that scale a channel do not, `brightness(2)` being twice as bright.
function amount(text: string, kind: number): number {
  if (text === "") return 1;
  const n = Number.parseFloat(text);
  if (!Number.isFinite(n)) return 1;
  const value = text.endsWith("%") ? n / 100 : n;
  const interpolates = kind === 4 || kind === 6 || kind === 7 || kind === 9;
  if (interpolates) return Math.max(0, Math.min(1, value));
  return Math.max(0, value);
}

export type CanvasDirection = "ltr" | "rtl" | "inherit";
export type CanvasFontKerning = "auto" | "normal" | "none";
export type CanvasFontVariantCaps = "normal" | "small-caps" | "all-small-caps"
  | "petite-caps" | "all-petite-caps" | "unicase" | "titling-caps";
export type CanvasFontStretch = "ultra-condensed" | "extra-condensed" | "condensed"
  | "semi-condensed" | "normal" | "semi-expanded" | "expanded" | "extra-expanded"
  | "ultra-expanded";
export type CanvasTextRendering = "auto" | "optimizeSpeed" | "optimizeLegibility"
  | "geometricPrecision";

/// The features each caps value maps to, which `runtime/skia.cc` turns into
/// the OpenType tags the CSS Fonts specification names for them.
const CAPS: Record<string, number> = {
  normal: 0, "small-caps": 1, "all-small-caps": 2, "petite-caps": 3,
  "all-petite-caps": 4, unicase: 5, "titling-caps": 6,
};

const RENDERING: Record<string, number> = {
  auto: 0, optimizeSpeed: 1, optimizeLegibility: 2, geometricPrecision: 3,
};

/// CSS's nine widths, which are `SkFontStyle`'s nine.
const STRETCH: Record<string, number> = {
  "ultra-condensed": 1, "extra-condensed": 2, condensed: 3, "semi-condensed": 4,
  normal: 5, "semi-expanded": 6, expanded: 7, "extra-expanded": 8,
  "ultra-expanded": 9,
};

export type PredefinedColorSpace = "srgb" | "srgb-linear" | "display-p3" | "display-p3-linear";
export type CanvasColorType = "unorm8" | "float16";

export type ImageSmoothingQuality = "low" | "medium" | "high";

const QUALITY: Record<string, number> = { low: 0, medium: 1, high: 2 };

export type GlobalCompositeOperation = "source-over" | "source-in" | "source-out"
  | "source-atop" | "destination-over" | "destination-in" | "destination-out"
  | "destination-atop" | "lighter" | "copy" | "xor" | "multiply" | "screen"
  | "overlay" | "darken" | "lighten" | "color-dodge" | "color-burn" | "hard-light"
  | "soft-light" | "difference" | "exclusion" | "hue" | "saturation" | "color"
  | "luminosity";

/// The standard's own order, which is the order `COMPOSITE` in
/// `runtime/skia.cc` reads: the two are one list and it is spelled twice.
const COMPOSITE: Record<string, number> = {
  "source-over": 0, "source-in": 1, "source-out": 2, "source-atop": 3,
  "destination-over": 4, "destination-in": 5, "destination-out": 6,
  "destination-atop": 7, lighter: 8, copy: 9, xor: 10, multiply: 11,
  screen: 12, overlay: 13, darken: 14, lighten: 15, "color-dodge": 16,
  "color-burn": 17, "hard-light": 18, "soft-light": 19, difference: 20,
  exclusion: 21, hue: 22, saturation: 23, color: 24, luminosity: 25,
};

const REPEAT: Record<string, number> = {
  repeat: 0, "repeat-x": 1, "repeat-y": 2, "no-repeat": 3,
};

/// `place_text` in the shim reads these: left, right and centre are fixed,
/// and start and end follow `direction`.
const ALIGN: Record<string, number> = { left: 0, right: 1, center: 2, start: 3, end: 4 };
const BASELINE: Record<string, number> = {
  top: 0, middle: 1, bottom: 2, alphabetic: 3, hanging: 4, ideographic: 5,
};
const CAP: Record<string, number> = { butt: 0, round: 1, square: 2 };
const JOIN: Record<string, number> = { miter: 0, round: 1, bevel: 2 };

// ---- canvases ------------------------------------------------------------

export type OffscreenRenderingContextId = "2d" | "bitmaprenderer" | "webgl" | "webgl2" | "webgpu";

export interface ImageEncodeOptions {
  type?: string;
  quality?: number;
}

export interface ImageBitmapRenderingContextSettings {
  alpha?: boolean;
}

const ENCODINGS: Record<string, number> = { "image/png": 0, "image/jpeg": 1, "image/webp": 2 };

/// A canvas a program makes rather than a window: drawn into through its 2D
/// context and read back as pixels, as an image or as a file, on the same
/// device every other canvas on this thread draws on.
export class OffscreenCanvas {
  private _width: number;
  private _height: number;
  private _2d: OffscreenCanvasRenderingContext2D | null = null;
  private _bitmap: ImageBitmapRenderingContext | null = null;
  private _gpu: GPUCanvasContext<OffscreenCanvas> | null = null;
  private _surfaceHandle: SkiaValue | null = null;
  private _raster = false;
  private _surfaceFlags = 0;
  private readonly _events = new EventTarget();
  oncontextlost: ((event: Event) => void) | null = null;
  oncontextrestored: ((event: Event) => void) | null = null;

  constructor(width: number, height: number) {
    this._width = enforceRange(width, "width");
    this._height = enforceRange(height, "height");
  }

  get width(): number { return this._width; }
  set width(value: number) {
    this._width = enforceRange(value, "width");
    this._resized();
  }

  get height(): number { return this._height; }
  set height(value: number) {
    this._height = enforceRange(value, "height");
    this._resized();
  }

  getContext(contextId: "2d", options?: CanvasRenderingContext2DSettings | null):
    OffscreenCanvasRenderingContext2D | null;
  getContext(contextId: "bitmaprenderer", options?: ImageBitmapRenderingContextSettings | null):
    ImageBitmapRenderingContext | null;
  getContext(contextId: "webgpu", options?: null): GPUCanvasContext<OffscreenCanvas> | null;
  getContext(contextId: "webgl" | "webgl2", options?: null): null;
  // The implementation takes the 2D settings, of which the bitmap
  // renderer's one member is a part.
  getContext(contextId: OffscreenRenderingContextId,
      options?: CanvasRenderingContext2DSettings | null):
      OffscreenCanvasRenderingContext2D | ImageBitmapRenderingContext
      | GPUCanvasContext<OffscreenCanvas> | null {
    if (contextId === "webgpu") {
      if (this._2d !== null || this._bitmap !== null) return null;
      if (this._gpu !== null) return this._gpu;
      const made = new GPUCanvasContext<OffscreenCanvas>(null, this, this);
      this._gpu = made;
      return made;
    }
    if (this._gpu !== null) return null;
    if (contextId === "2d") {
      if (this._bitmap !== null) return null;
      if (this._2d !== null) return this._2d;
      const settings = settledSettings(options);
      this._raster = settings.willReadFrequently === true;
      this._surfaceFlags = (settings.alpha === false ? 1 : 0)
        | (settings.colorSpace === "display-p3" ? 2 : 0)
        | (settings.colorType === "float16" ? 4 : 0);
      this._2d = new OffscreenCanvasRenderingContext2D(this._surface(), this, settings);
      return this._2d;
    }
    if (contextId === "bitmaprenderer") {
      if (this._2d !== null) return null;
      if (this._bitmap !== null) return this._bitmap;
      this._raster = true;
      this._surfaceFlags = options?.alpha === false ? 1 : 0;
      this._bitmap = new ImageBitmapRenderingContext(this);
      return this._bitmap;
    }
    // Neither WebGL is built, which is the answer a browser without it gives.
    return null;
  }

  /// What the canvas holds, as an image, leaving the canvas transparent.
  transferToImageBitmap(): ImageBitmap {
    if (this._2d === null && this._bitmap === null && this._gpu === null) {
      throw domError("InvalidStateError", "this canvas has no context to transfer from");
    }
    if (this._width === 0 || this._height === 0) {
      throw domError("InvalidStateError", "this canvas has no pixels");
    }
    const gpuContext = this._gpu;
    if (gpuContext !== null) {
      // The texture goes with the bitmap and the context makes another,
      // which is how the standard empties a WebGPU canvas.
      const taken = new ImageBitmap(this._imageOrTransparent());
      gpuContext._expire();
      return taken;
    }
    return new ImageBitmap(raw.transfer(this._surface()));
  }

  /// The canvas as a file: PNG unless `type` names JPEG or WebP, which are
  /// the other two this build encodes, and PNG for a type it does not.
  async convertToBlob(options?: ImageEncodeOptions): Promise<Blob> {
    if (this._width === 0 || this._height === 0) {
      throw domError("IndexSizeError", "a canvas with no pixels has no file");
    }
    const asked = (options?.type ?? "image/png").toLowerCase();
    const kind = ENCODINGS[asked];
    const type = kind === undefined ? "image/png" : asked;
    const quality = options?.quality ?? Number.NaN;
    const bytes = this._gpu !== null
      ? raw.encodeImage(this._imageOrTransparent(), kind ?? 0, quality)
      : raw.encode(this._surface(), kind ?? 0, quality);
    return new Blob([bytes], { type });
  }

  addEventListener(type: string, listener: (event: Event) => void): void {
    this._events.addEventListener(type, listener);
  }

  removeEventListener(type: string, listener: (event: Event) => void): void {
    this._events.removeEventListener(type, listener);
  }

  dispatchEvent(event: Event): boolean {
    return this._events.dispatchEvent(event);
  }

  /// The surface, made the first time something needs it. A canvas of no
  /// width or height still gets one pixel to draw into, which nothing reads:
  /// every member that would read it refuses a canvas that size first.
  _surface(): SkiaValue {
    const existing = this._surfaceHandle;
    if (existing !== null) return existing;
    const made = raw.offscreen(raw.sharedContext(), Math.max(1, this._width),
      Math.max(1, this._height), this._raster, this._surfaceFlags);
    this._surfaceHandle = made;
    return made;
  }

  /// The surface where there is one: a canvas nothing has drawn into is a
  /// transparent picture, which drawing it can skip.
  _surfaceOrNull(): SkiaValue | null {
    return this._surfaceHandle;
  }

  _isWebGPU(): boolean { return this._gpu !== null; }

  /// What the canvas holds now as an image, or null for a canvas nothing has
  /// drawn into. A WebGPU canvas's is its current texture, read where it is.
  _image(): SkiaValue | null {
    const gpuContext = this._gpu;
    if (gpuContext !== null) {
      const texture = gpuContext._offscreenTexture();
      const flags = (gpuContext._opaque() ? 1 : 0) | (gpuContext._displayP3() ? 2 : 0);
      return texture === null ? null : raw.textureImage(texture._handle, flags);
    }
    const surface = this._surfaceHandle;
    return surface === null ? null : raw.snapshot(surface);
  }

  /// The same, with a canvas nothing has drawn into answering its
  /// transparent black rather than null.
  _imageOrTransparent(): SkiaValue {
    const image = this._image();
    if (image !== null) return image;
    return raw.snapshot(this._surface());
  }

  _externalWidth(): number { return this._width; }
  _externalHeight(): number { return this._height; }

  _copyExternalImage(queue: GPUQueue, copy: GPUExternalImageCopy): void {
    copyImage(this._imageOrTransparent(), queue, copy);
  }

  /// A new size is a new bitmap, transparent, and a context back at its
  /// defaults, which is what the standard makes of setting either dimension.
  private _resized(): void {
    const surface = this._surfaceHandle;
    if (surface === null) return;
    raw.resize(surface, Math.max(1, this._width), Math.max(1, this._height));
    if (this._2d !== null) this._2d._defaults();
  }
}

/// A canvas's `bitmaprenderer` context, which shows one image at a time and
/// takes it over: the bitmap it is given is closed.
export class ImageBitmapRenderingContext {
  constructor(private readonly _canvas: OffscreenCanvas) {}

  get canvas(): OffscreenCanvas { return this._canvas; }

  transferFromImageBitmap(bitmap: ImageBitmap | null): void {
    if (bitmap === null) {
      raw.show(this._canvas._surface(), null);
      return;
    }
    raw.show(this._canvas._surface(), bitmap._live());
    bitmap.close();
  }
}

/// A window's 2D context, and the WebGPU context under it.
///
/// The frame is `begin()`, draw, `present()`: a canvas is made over the
/// texture the swapchain handed out, and the same swapchain presents it.
export class CanvasSurface {
  private _skia: SkiaValue;
  private _context: GPUCanvasContext | null;
  private _texture: GPUTexture | null = null;
  private _2d: CanvasRenderingContext2D | null = null;
  private _width = 0;
  private _height = 0;
  private _presentListeners: ((surface: CanvasSurface) => void)[] = [];
  /// The device every canvas on this thread draws on, which a program may
  /// use for WebGPU work of its own beside the 2D drawing.
  readonly device: GPUDevice;

  constructor(context: GPUCanvasContext | null, device: GPUDevice, skia: SkiaValue) {
    this._context = context;
    this.device = device;
    this._skia = skia;
  }

  get fontFamilies(): number { return raw.families(this._skia); }

  /// The size the last frame was begun at, in pixels.
  get width(): number { return this._width; }
  get height(): number { return this._height; }

  /// The frame's texture, for WebGPU work of the program's own that draws
  /// into the same frame the 2D context does. The 2D drawing reaches the
  /// device at `present`, after whatever the program submitted before it, so
  /// a scene rendered and submitted between `begin` and `present` is under
  /// the 2D context's drawing rather than over it.
  get texture(): GPUTexture {
    const texture = this._texture;
    if (texture === null) throw domError("InvalidStateError", "no frame has begun");
    return texture;
  }

  /// The canvas for this frame, and the same context object every time.
  ///
  /// A page's `getContext("2d")` answers one object for the life of the
  /// canvas and its state survives every frame, so the context here is made
  /// once and pointed at the frame's own surface.
  begin(width: number, height: number): CanvasRenderingContext2D {
    if (this._context === null) {
      throw domError("InvalidStateError", "overlay surface has no window context; use beginTexture()");
    }
    this._width = width;
    this._height = height;
    const texture = this._context.getCurrentTexture();
    this._texture = texture;
    return this._target(texture, width, height);
  }

  /// Targets any WebGPU `GPUTexture` on `canvasDevice()` directly for zero-copy
  /// 2D HUD compositing over a 3D WebGPU render pass, followed by `present()`.
  beginTexture(texture: GPUTexture): CanvasRenderingContext2D {
    const width = texture.width;
    const height = texture.height;
    this._width = width;
    this._height = height;
    this._texture = texture;
    return this._target(texture, width, height);
  }

  private _target(texture: GPUTexture, width: number, height: number): CanvasRenderingContext2D {
    const context = this._2d;
    if (context !== null) {
      raw.retarget(this._skia, context._handle, texture._handle, width, height);
      return context;
    }
    const made = new CanvasRenderingContext2D(
      raw.surface(this._skia, texture._handle, width, height), this);
    this._2d = made;
    return made;
  }

  present(): void {
    raw.flush(this._skia);
    if (this._presentListeners.length > 0) {
      const list = this._presentListeners.slice();
      for (let i = 0; i < list.length; i++) list[i]!(this);
    }
    this._texture = null;
  }

  _context2d(): CanvasRenderingContext2D | null { return this._2d; }

  _addPresentListener(listener: (surface: CanvasSurface) => void): void {
    if (this._presentListeners.indexOf(listener) < 0) this._presentListeners.push(listener);
  }

  _removePresentListener(listener: (surface: CanvasSurface) => void): void {
    const idx = this._presentListeners.indexOf(listener);
    if (idx >= 0) this._presentListeners.splice(idx, 1);
  }

}

/// The device every canvas on this thread draws on.
///
/// Beyond the standard, and named so: a page's WebGPU and its canvases meet
/// only through copies. Here they meet on one device where a program asks for
/// this one, so a texture it renders is drawn by a 2D context without a
/// copy, and a 2D image copied into one of its textures is one draw on the
/// GPU. Any other device works too, through memory.
export function canvasDevice(): GPUDevice {
  const skia = raw.sharedContext();
  return new GPUDevice(raw.contextDevice(skia), "canvas", "",
    new GPUAdapterInfo(raw.contextAdapter(skia)));
}

export interface CanvasSurfaceOptions {
  presentMode?: GPUPresentMode;
  alphaMode?: GPUCanvasAlphaMode;
}

/// Creates a zero-copy 2D HUD overlay surface on `canvasDevice()`. Call
/// `overlay.beginTexture(texture)` after submitting a WebGPU 3D pass into
/// `texture`, draw HUD elements with the returned `CanvasRenderingContext2D`,
/// and call `overlay.present()` to flush Skia's commands onto the shared queue.
export function createOverlay(): CanvasSurface {
  const skia = raw.sharedContext();
  return new CanvasSurface(null, canvasDevice(), skia);
}

/// The 2D context of a window, with the WebGPU surface under it configured
/// to be drawn into rather than rendered to by a pipeline. The device is the
/// one every canvas on this thread shares, so an `OffscreenCanvas` drawn
/// into beforehand can be drawn into the window.
export async function getContext(window: Window,
    options: CanvasSurfaceOptions = {}): Promise<CanvasSurface> {
  const skia = raw.sharedContext();
  const device = canvasDevice();
  const context = gpu.getContext(window);
  context.configure({
    device,
    format: gpu.getPreferredCanvasFormat(),
    // Skia renders into it and a program may sample it, which is the usage
    // a page's canvas has too.
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
    alphaMode: options.alphaMode ?? "opaque",
    presentMode: options.presentMode,
  });
  return new CanvasSurface(context, device, skia);
}

export interface WindowCanvasStyle {
  width: string;
  height: string;
  cursor: string;
  touchAction: string;
  msTouchAction?: string;
  msContentZooming?: string;
}

/// Maps a standard DOM event type name back to the underlying `WindowEvent`
/// type(s) emitted by `Window`.
function windowEventKindsFor(domType: string): string[] {
  switch (domType) {
    case "pointermove":
    case "mousemove":
      return ["pointerMove"];
    case "pointerdown":
    case "mousedown":
      return ["pointerDown"];
    case "pointerup":
    case "mouseup":
      return ["pointerUp"];
    case "wheel":
      return ["pointerWheel"];
    case "keydown":
      return ["keyDown"];
    case "keyup":
      return ["keyUp"];
    case "focus":
    case "blur":
      return ["focus"];
    case "resize":
      return ["resize"];
    case "close":
      return ["close"];
    default:
      return [domType];
  }
}

/// Real on-screen hardware-accelerated canvas backed by a live SDL3 `Window`
/// and its Dawn Vulkan swapchain (`getContext("webgpu")` or `getContext("2d")`).
///
/// Implements the standard Web `<canvas>` / `HTMLCanvasElement` shape so
/// WebGPU, Canvas 2D, PixiJS, and Three.js render directly to a real desktop
/// window instead of an `OffscreenCanvas`.
export class WindowCanvas {
  readonly window: Window;
  readonly style: WindowCanvasStyle;
  private _kind: "none" | "2d" | "webgpu" = "none";
  private _gpuContext: GPUCanvasContext | null = null;
  private _surface: CanvasSurface | null = null;
  private _2d: CanvasRenderingContext2D | null = null;
  private _2dSurfaceOptions: CanvasSurfaceOptions = {};
  private _events = new EventTarget();
  private _domWrappers = new Map<string, { listener: (ev: Event) => void; kind: string; wrapped: (ev: WindowEvent) => void }[]>();

  constructor(window: Window, options: CanvasSurfaceOptions = {}) {
    this.window = window;
    this._2dSurfaceOptions = options;
    this.style = {
      width: `${window.width}px`,
      height: `${window.height}px`,
      cursor: "default",
      touchAction: "none",
    };
  }

  get width(): number { return this.window.pixelWidth; }
  set width(value: number) {
    const px = Math.max(1, Math.trunc(value));
    const scale = this.window.devicePixelRatio || 1;
    const logicalW = Math.max(1, Math.round(px / scale));
    if (logicalW !== this.window.width) {
      this.window.resize(logicalW, this.window.height);
      this.style.width = `${logicalW}px`;
    }
  }

  get height(): number { return this.window.pixelHeight; }
  set height(value: number) {
    const px = Math.max(1, Math.trunc(value));
    const scale = this.window.devicePixelRatio || 1;
    const logicalH = Math.max(1, Math.round(px / scale));
    if (logicalH !== this.window.height) {
      this.window.resize(this.window.width, logicalH);
      this.style.height = `${logicalH}px`;
    }
  }

  get clientWidth(): number { return this.window.width; }
  get clientHeight(): number { return this.window.height; }
  get offsetWidth(): number { return this.window.width; }
  get offsetHeight(): number { return this.window.height; }

  getBoundingClientRect(): DOMRect {
    return new DOMRect(0, 0, this.window.width, this.window.height);
  }

  getContext(type: "webgpu", options?: null): GPUCanvasContext | null;
  getContext(type: "2d", options?: CanvasRenderingContext2DSettings | null): CanvasRenderingContext2D | null;
  getContext(
    type: string,
    options?: CanvasRenderingContext2DSettings | null,
  ): GPUCanvasContext | CanvasRenderingContext2D | null {
    if (type === "webgpu") {
      if (this._kind === "2d") return null;
      this._kind = "webgpu";
      if (this._gpuContext === null) {
        this._gpuContext = gpu.getContext(this.window);
      }
      return this._gpuContext;
    }
    if (type === "2d") {
      if (this._kind === "webgpu") return null;
      this._kind = "2d";
      if (this._surface === null) {
        const skia = raw.sharedContext();
        const device = canvasDevice();
        const ctx = gpu.getContext(this.window);
        const alphaMode: GPUCanvasAlphaMode =
          options?.alpha === false ? "opaque" : (this._2dSurfaceOptions.alphaMode ?? "opaque");
        ctx.configure({
          device,
          format: gpu.getPreferredCanvasFormat(),
          usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING | GPUTextureUsage.COPY_SRC,
          alphaMode,
          presentMode: this._2dSurfaceOptions.presentMode,
        });
        this._surface = new CanvasSurface(ctx, device, skia);
      }
      return this.beginFrame();
    }
    return null;
  }

  /// Acquires the current desktop swapchain frame for 2D rendering. Called
  /// automatically by `getContext("2d")`; call once per frame in a 2D loop
  /// followed by `present()`.
  beginFrame(): CanvasRenderingContext2D {
    const surface = this._surface;
    if (surface === null) {
      throw domError("InvalidStateError", "WindowCanvas has no 2D context; call getContext(\"2d\") first");
    }
    const ctx = surface.begin(this.window.pixelWidth, this.window.pixelHeight);
    this._2d = ctx;
    return ctx;
  }

  /// Flushes pending 2D Skia Graphite draws to the window's swapchain.
  present(): void {
    if (this._surface !== null) {
      this._surface.present();
    }
  }

  requestAnimationFrame(cb: (timestamp: number) => void): number {
    return this.window.requestAnimationFrame(cb);
  }

  cancelAnimationFrame(id: number): void {
    this.window.cancelAnimationFrame(id);
  }

  addEventListener(type: string, listener: (ev: Event) => void, options?: boolean | WindowEventListenerOptions): void {
    this._events.addEventListener(type, listener);
    const winOpts: WindowEventListenerOptions | undefined = typeof options === "boolean" ? undefined : options;
    const kinds = windowEventKindsFor(type);
    let bucket = this._domWrappers.get(type);
    if (bucket === undefined) {
      bucket = [];
      this._domWrappers.set(type, bucket);
    }
    for (let i = 0; i < kinds.length; i++) {
      const kind = kinds[i]!;
      const wrapped = (wev: WindowEvent): void => {
        const domEv = toDOMEvent(wev);
        if (domEv !== null && (domEv.type === type || (type === "mousemove" && domEv.type === "pointermove") || (type === "mousedown" && domEv.type === "pointerdown") || (type === "mouseup" && domEv.type === "pointerup"))) {
          listener(domEv);
        }
      };
      bucket.push({ listener, kind, wrapped });
      this.window.addEventListener(kind, wrapped, winOpts);
    }
  }

  removeEventListener(type: string, listener: (ev: Event) => void, _options?: boolean | WindowEventListenerOptions): void {
    this._events.removeEventListener(type, listener);
    const bucket = this._domWrappers.get(type);
    if (bucket === undefined) return;
    for (let i = bucket.length - 1; i >= 0; i--) {
      if (bucket[i]!.listener === listener) {
        const entry = bucket[i]!;
        this.window.removeEventListener(entry.kind, entry.wrapped);
        bucket.splice(i, 1);
      }
    }
  }

  dispatchEvent(event: Event): boolean {
    return this._events.dispatchEvent(event);
  }

  close(): void {
    this._domWrappers.clear();
    this._2d = null;
    this._surface = null;
    if (this._gpuContext !== null) {
      this._gpuContext.unconfigure();
      this._gpuContext = null;
    }
    this.window.close();
  }
}

/// Standard WHATWG HTML Canvas 2D mixin interfaces implemented by
/// `CanvasRenderingContext2D` and `OffscreenCanvasRenderingContext2D`.
export interface CanvasState {
  save(): void;
  restore(): void;
  reset(): void;
  isContextLost(): boolean;
}

export interface CanvasTransform {
  scale(x: number, y: number): void;
  rotate(angle: number): void;
  translate(x: number, y: number): void;
  transform(a: number, b: number, c: number, d: number, e: number, f: number): void;
  getTransform(): DOMMatrix;
  setTransform(a: number, b: number, c: number, d: number, e: number, f: number): void;
  setTransform(transform?: DOMMatrix2DInit): void;
  resetTransform(): void;
}

export interface CanvasCompositing {
  globalAlpha: number;
  globalCompositeOperation: GlobalCompositeOperation;
}

export interface CanvasImageSmoothing {
  imageSmoothingEnabled: boolean;
  imageSmoothingQuality: ImageSmoothingQuality;
}

export interface CanvasFillStrokeStyles {
  fillStyle: string | CanvasGradient | CanvasPattern;
  strokeStyle: string | CanvasGradient | CanvasPattern;
  createLinearGradient(x0: number, y0: number, x1: number, y1: number): CanvasGradient;
  createRadialGradient(x0: number, y0: number, r0: number, x1: number, y1: number, r1: number): CanvasGradient;
  createConicGradient(startAngle: number, x: number, y: number): CanvasGradient;
  createPattern(image: CanvasImageSource, repetition: string | null): CanvasPattern | null;
}

export interface CanvasShadowStyles {
  shadowBlur: number;
  shadowColor: string;
  shadowOffsetX: number;
  shadowOffsetY: number;
}

export interface CanvasFilters {
  filter: string;
}

export interface CanvasRect {
  clearRect(x: number, y: number, w: number, h: number): void;
  fillRect(x: number, y: number, w: number, h: number): void;
  strokeRect(x: number, y: number, w: number, h: number): void;
}

export interface CanvasDrawPath {
  beginPath(): void;
  fill(path: Path2D, fillRule?: CanvasFillRule): void;
  fill(fillRule?: CanvasFillRule): void;
  stroke(path?: Path2D): void;
  clip(path: Path2D, fillRule?: CanvasFillRule): void;
  clip(fillRule?: CanvasFillRule): void;
  isPointInPath(path: Path2D, x: number, y: number, fillRule?: CanvasFillRule): boolean;
  isPointInPath(x: number, y: number, fillRule?: CanvasFillRule): boolean;
  isPointInStroke(path: Path2D, x: number, y: number): boolean;
  isPointInStroke(x: number, y: number): boolean;
}

export interface CanvasText {
  fillText(text: string, x: number, y: number, maxWidth?: number): void;
  strokeText(text: string, x: number, y: number, maxWidth?: number): void;
  measureText(text: string): TextMetrics;
}

export interface CanvasDrawImage {
  drawImage(image: CanvasImageSource, dx: number, dy: number): void;
  drawImage(image: CanvasImageSource, dx: number, dy: number, dw: number, dh: number): void;
  drawImage(image: CanvasImageSource, sx: number, sy: number, sw: number, sh: number,
      dx: number, dy: number, dw: number, dh: number): void;
}

export interface CanvasImageData {
  createImageData(sw: number, sh: number, settings?: ImageDataSettings): ImageData;
  createImageData(imageData: ImageData): ImageData;
  getImageData(sx: number, sy: number, sw: number, sh: number, settings?: ImageDataSettings): ImageData;
  putImageData(imageData: ImageData, dx: number, dy: number): void;
  putImageData(imageData: ImageData, dx: number, dy: number, dirtyX: number, dirtyY: number,
      dirtyWidth: number, dirtyHeight: number): void;
}

export interface CanvasPathDrawingStyles {
  lineCap: CanvasLineCap;
  lineDashOffset: number;
  lineJoin: CanvasLineJoin;
  lineWidth: number;
  miterLimit: number;
  getLineDash(): number[];
  setLineDash(segments: number[]): void;
}

export interface CanvasTextDrawingStyles {
  direction: CanvasDirection;
  font: string;
  fontKerning: CanvasFontKerning;
  fontStretch: CanvasFontStretch;
  fontVariantCaps: CanvasFontVariantCaps;
  letterSpacing: string;
  textAlign: CanvasTextAlign;
  textBaseline: CanvasTextBaseline;
  textRendering: CanvasTextRendering;
  wordSpacing: string;
}

export interface CanvasPath {
  arc(x: number, y: number, radius: number, startAngle: number, endAngle: number, counterclockwise?: boolean): void;
  arcTo(x1: number, y1: number, x2: number, y2: number, radius: number): void;
  bezierCurveTo(cp1x: number, cp1y: number, cp2x: number, cp2y: number, x: number, y: number): void;
  closePath(): void;
  ellipse(x: number, y: number, radiusX: number, radiusY: number, rotation: number,
      startAngle: number, endAngle: number, counterclockwise?: boolean): void;
  lineTo(x: number, y: number): void;
  moveTo(x: number, y: number): void;
  quadraticCurveTo(cpx: number, cpy: number, x: number, y: number): void;
  rect(x: number, y: number, w: number, h: number): void;
  roundRect(x: number, y: number, w: number, h: number,
      radii?: number | DOMPointInit | (number | DOMPointInit)[]): void;
}

/// Wraps a real native SDL3 `Window` as a standard Web `<canvas>` supporting
/// `getContext("webgpu")` and `getContext("2d")` directly on its hardware swapchain.
export function createWindowCanvas(window: Window, options: CanvasSurfaceOptions = {}): WindowCanvas {
  return new WindowCanvas(window, options);
}
