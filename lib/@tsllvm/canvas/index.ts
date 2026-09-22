// Canvas 2D, as the standard spells it, over Skia Graphite.
//
// What draws is the device the WebGPU surface already made, and what is drawn
// into is the texture that surface acquired: `getContext(window)` below
// configures the window's WebGPU context and hands its device to Skia, so a
// program has one adapter, one device and one swapchain however many APIs it
// draws with. `docs/design/canvas.md` is why that is the whole design.
//
// The surface here is the part that is built. A member of
// `CanvasRenderingContext2D` that is not on this class yet is an error
// naming it, which is the same answer the compiler gives for a member of any
// other surface it has not reached.

import * as raw from "tsllvm:canvas/raw";
import { gpu, GPUTextureUsage, type GPUCanvasContext, type GPUDevice,
  type GPUTexture } from "tsllvm:webgpu";
import type { Window } from "tsllvm:window";

/// A CSS colour as the number Skia holds, which is `AARRGGBB`.
///
/// The standard's `fillStyle` is a string, and a string is what a program
/// writes; parsing it here rather than in the shim keeps one spelling of the
/// rules and keeps the boundary numeric.
function colour(value: string): number {
  const text = value.trim().toLowerCase();
  if (text.startsWith("#")) {
    const hex = text.slice(1);
    if (hex.length === 3 || hex.length === 4) {
      let out = hex.length === 4 ? Number.parseInt(hex[3]!.repeat(2), 16) : 255;
      out = (out * 0x1000000)
        + Number.parseInt(hex[0]!.repeat(2), 16) * 0x10000
        + Number.parseInt(hex[1]!.repeat(2), 16) * 0x100
        + Number.parseInt(hex[2]!.repeat(2), 16);
      return out;
    }
    if (hex.length === 6 || hex.length === 8) {
      const alpha = hex.length === 8 ? Number.parseInt(hex.slice(6, 8), 16) : 255;
      return alpha * 0x1000000 + Number.parseInt(hex.slice(0, 6), 16);
    }
  }
  const call = text.match(/^rgba?\(([^)]*)\)$/);
  if (call !== null) {
    const parts = call[1]!.split(",").map(p => Number.parseFloat(p.trim()));
    const r = Math.max(0, Math.min(255, Math.round(parts[0] ?? 0)));
    const g = Math.max(0, Math.min(255, Math.round(parts[1] ?? 0)));
    const b = Math.max(0, Math.min(255, Math.round(parts[2] ?? 0)));
    const a = Math.max(0, Math.min(255, Math.round((parts[3] ?? 1) * 255)));
    return a * 0x1000000 + r * 0x10000 + g * 0x100 + b;
  }
  const named = NAMED[text];
  if (named !== undefined) return named;
  // What the standard says of a value it cannot parse: the style is left as
  // it was, which the caller does by keeping the old number.
  return -1;
}

const NAMED: Record<string, number> = {
  black: 0xff000000, white: 0xffffffff, red: 0xffff0000, green: 0xff008000,
  blue: 0xff0000ff, yellow: 0xffffff00, cyan: 0xff00ffff, magenta: 0xffff00ff,
  gray: 0xff808080, grey: 0xff808080, orange: 0xffffa500, purple: 0xff800080,
  transparent: 0x00000000,
};

/// The font shorthand's size and family, which is as much of it as this
/// reads today: `"32px Inter"` is thirty-two pixels of Inter.
function parseFont(value: string): { size: number; family: string } {
  // Read rather than matched: a group with a count in it needs a
  // backtracking stack, which this compiler's regular expressions do not
  // have, and the shorthand is simple enough to walk.
  const at = value.indexOf("px");
  if (at < 0) return { size: 16, family: "" };
  const words = value.slice(0, at).trim().split(" ");
  const size = Number.parseFloat(words[words.length - 1] ?? "");
  const family = value.slice(at + 2).trim();
  return { size: Number.isFinite(size) ? size : 16, family };
}

/// A CSS length in pixels, which is what every one of the text properties
/// takes. A value the grammar does not allow leaves the property alone,
/// which is what `NaN` says to the caller.
function cssLength(value: string): number {
  const text = value.trim().toLowerCase();
  if (text === "normal") return 0;
  const n = Number.parseFloat(text);
  if (!Number.isFinite(n)) return Number.NaN;
  if (text.endsWith("em")) return Number.NaN;  // needs the font, which is not read yet
  return n;
}

export class CanvasRenderingContext2D {
  private _fill = 0xff000000;
  private _stroke = 0xff000000;
  private _lineWidth = 1;
  private _font = "10px sans-serif";
  private _lineCap: CanvasLineCap = "butt";
  private _lineJoin: CanvasLineJoin = "miter";
  private _miterLimit = 10;
  private _alpha = 1;
  private _align: CanvasTextAlign = "start";
  private _baseline: CanvasTextBaseline = "alphabetic";
  private _metrics = new Float64Array(7);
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
  private _lang = "";
  _handle: SkiaValue;

  /// The defaults go onto the canvas rather than only into the fields.
  /// Skia's own are not the standard's: a fresh `SkFont` is sixteen pixels
  /// of the platform's default family where the standard says ten, so a
  /// program that never assigns `font` used to read one size and draw
  /// another.
  constructor(handle: SkiaValue) {
    this._handle = handle;
    this._retarget(handle);
  }

  /// The same context over the next frame's canvas.
  ///
  /// A page's context outlives its frames and keeps its state, so this one
  /// does too: the handle is replaced and every property is written onto the
  /// new canvas, rather than the program getting a fresh context whose fill
  /// style has silently gone back to black.
  _retarget(handle: SkiaValue): void {
    this._handle = handle;
    raw.setFill(handle, this._fill);
    raw.setStroke(handle, this._stroke, this._lineWidth);
    raw.setLineStyle(handle, CAP[this._lineCap] ?? 0, JOIN[this._lineJoin] ?? 0, this._miterLimit);
    raw.setAlpha(handle, this._alpha);
    raw.setTextAlign(handle, ALIGN[this._align] ?? 0, BASELINE[this._baseline] ?? 3);
    const font = parseFont(this._font);
    raw.setFont(handle, font.family, font.size, STRETCH[this._stretch] ?? 5);
    this._textStyle();
    if (this._lang !== "") raw.setLang(handle, this._lang);
    raw.setComposite(handle, COMPOSITE[this._composite] ?? 0);
    raw.setShadow(handle, this._shadowColour, this._shadowBlur, this._shadowX, this._shadowY);
    if (this._dash.length > 0) raw.setLineDash(handle, this._dash, this._dashOffset);
    raw.setSmoothing(handle, this._smoothing ? 1 : 0, QUALITY[this._quality] ?? 0);
    if (this._filter !== "none") raw.setFilter(handle, parseFilter(this._filter));
    if (this._fillPaint !== null) raw.setFillPaint(handle, this._fillPaint._handle);
    if (this._strokePaint !== null) raw.setStrokePaint(handle, this._strokePaint._handle);
  }

  get fillStyle(): string | CanvasGradient | CanvasPattern {
    if (this._fillPaint !== null) return this._fillPaint;
    return "#" + (this._fill & 0xffffff).toString(16).padStart(6, "0");
  }
  set fillStyle(value: string | CanvasGradient | CanvasPattern) {
    if (typeof value === "string") {
      const parsed = colour(value);
      // What the standard says of a value it cannot parse: the style stays
      // as it was, gradient and all.
      if (parsed < 0) return;
      this._fillPaint = null;
      this._fill = parsed;
      raw.setFill(this._handle, parsed);
      return;
    }
    this._fillPaint = value;
    raw.setFillPaint(this._handle, value._handle);
  }

  get strokeStyle(): string | CanvasGradient | CanvasPattern {
    if (this._strokePaint !== null) return this._strokePaint;
    return "#" + (this._stroke & 0xffffff).toString(16).padStart(6, "0");
  }
  set strokeStyle(value: string | CanvasGradient | CanvasPattern) {
    if (typeof value === "string") {
      const parsed = colour(value);
      if (parsed < 0) return;
      this._strokePaint = null;
      this._stroke = parsed;
      raw.setStroke(this._handle, parsed, this._lineWidth);
      return;
    }
    this._strokePaint = value;
    raw.setStrokePaint(this._handle, value._handle);
  }

  get lineWidth(): number { return this._lineWidth; }
  set lineWidth(value: number) {
    if (!(value > 0) || !Number.isFinite(value)) return;
    this._lineWidth = value;
    raw.setStroke(this._handle, this._stroke, value);
  }

  get font(): string { return this._font; }
  set font(value: string) {
    const parsed = parseFont(value);
    this._font = value;
    raw.setFont(this._handle, parsed.family, parsed.size, STRETCH[this._stretch] ?? 5);
  }

  clearRect(x: number, y: number, width: number, height: number): void {
    raw.clearRect(this._handle, x, y, width, height);
  }

  fillRect(x: number, y: number, width: number, height: number): void {
    raw.fillRect(this._handle, x, y, width, height);
  }

  strokeRect(x: number, y: number, width: number, height: number): void {
    raw.strokeRect(this._handle, x, y, width, height);
  }

  fillText(text: string, x: number, y: number): void {
    raw.fillText(this._handle, text, x, y);
  }

  measureText(text: string): TextMetrics {
    raw.textMetrics(this._handle, text, this._metrics);
    // A copy, because the next call writes the same array and a program may
    // keep what it measured.
    return new TextMetrics(this._metrics.slice());
  }

  save(): void { raw.save(this._handle); }
  restore(): void { raw.restore(this._handle); }
  translate(x: number, y: number): void { raw.translate(this._handle, x, y); }
  rotate(angle: number): void { raw.rotate(this._handle, angle); }
  scale(x: number, y: number): void { raw.scale(this._handle, x, y); }

  strokeText(text: string, x: number, y: number): void {
    raw.strokeText(this._handle, text, x, y);
  }

  get globalAlpha(): number { return this._alpha; }
  set globalAlpha(value: number) {
    if (value >= 0 && value <= 1) {
      this._alpha = value;
      raw.setAlpha(this._handle, value);
    }
  }

  get lineCap(): CanvasLineCap { return this._lineCap; }
  set lineCap(value: CanvasLineCap) {
    this._lineCap = value;
    raw.setLineStyle(this._handle, CAP[value] ?? 0, JOIN[this._lineJoin] ?? 0, this._miterLimit);
  }

  get lineJoin(): CanvasLineJoin { return this._lineJoin; }
  set lineJoin(value: CanvasLineJoin) {
    this._lineJoin = value;
    raw.setLineStyle(this._handle, CAP[this._lineCap] ?? 0, JOIN[value] ?? 0, this._miterLimit);
  }

  get miterLimit(): number { return this._miterLimit; }
  set miterLimit(value: number) {
    if (value > 0) {
      this._miterLimit = value;
      raw.setLineStyle(this._handle, CAP[this._lineCap] ?? 0, JOIN[this._lineJoin] ?? 0, value);
    }
  }

  get textAlign(): CanvasTextAlign { return this._align; }
  set textAlign(value: CanvasTextAlign) {
    this._align = value;
    raw.setTextAlign(this._handle, ALIGN[value] ?? 0, BASELINE[this._baseline] ?? 3);
  }

  get textBaseline(): CanvasTextBaseline { return this._baseline; }
  set textBaseline(value: CanvasTextBaseline) {
    this._baseline = value;
    raw.setTextAlign(this._handle, ALIGN[this._align] ?? 0, BASELINE[value] ?? 3);
  }

  // ---- paths ----------------------------------------------------------

  beginPath(): void { raw.beginPath(this._handle); }
  moveTo(x: number, y: number): void { raw.moveTo(this._handle, null, x, y); }
  lineTo(x: number, y: number): void { raw.lineTo(this._handle, null, x, y); }

  quadraticCurveTo(cx: number, cy: number, x: number, y: number): void {
    raw.quadTo(this._handle, null, cx, cy, x, y);
  }

  bezierCurveTo(c1x: number, c1y: number, c2x: number, c2y: number, x: number, y: number): void {
    raw.cubicTo(this._handle, null, c1x, c1y, c2x, c2y, x, y);
  }

  arcTo(x1: number, y1: number, x2: number, y2: number, radius: number): void {
    raw.arcTo(this._handle, null, x1, y1, x2, y2, radius);
  }

  arc(x: number, y: number, radius: number, start: number, end: number,
      counterclockwise: boolean = false): void {
    raw.arc(this._handle, null, x, y, radius, start, end, counterclockwise);
  }

  ellipse(x: number, y: number, radiusX: number, radiusY: number, rotation: number,
      start: number, end: number, counterclockwise: boolean = false): void {
    raw.ellipse(this._handle, null, x, y, radiusX, radiusY, rotation, start, end,
      counterclockwise);
  }

  rect(x: number, y: number, width: number, height: number): void {
    raw.pathRect(this._handle, null, x, y, width, height);
  }

  roundRect(x: number, y: number, width: number, height: number, radii: number = 0): void {
    raw.pathRoundRect(this._handle, null, x, y, width, height, radii);
  }

  closePath(): void { raw.closePath(this._handle, null); }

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

  clip(pathOrRule?: Path2D | CanvasFillRule, rule?: CanvasFillRule): void {
    if (pathOrRule instanceof Path2D) {
      raw.clipPath(this._handle, pathOrRule._handle, rule === "evenodd");
    } else {
      raw.clipPath(this._handle, null, pathOrRule === "evenodd");
    }
  }

  isPointInPath(path: Path2D, x: number, y: number, rule?: CanvasFillRule): boolean;
  isPointInPath(x: number, y: number, rule?: CanvasFillRule): boolean;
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

  // ---- the transform ---------------------------------------------------

  transform(a: number, b: number, c: number, d: number, e: number, f: number): void {
    raw.transform(this._handle, a, b, c, d, e, f);
  }

  setTransform(a: number | DOMMatrix = 1, b: number = 0, c: number = 0, d: number = 1,
      e: number = 0, f: number = 0): void {
    if (typeof a === "number") raw.setTransform(this._handle, a, b, c, d, e, f);
    else raw.setTransform(this._handle, a.a, a.b, a.c, a.d, a.e, a.f);
  }

  resetTransform(): void { raw.resetTransform(this._handle); }

  getTransform(): DOMMatrix {
    raw.getTransform(this._handle, this._matrix);
    const m = this._matrix;
    return new DOMMatrix([m[0]!, m[1]!, m[2]!, m[3]!, m[4]!, m[5]!]);
  }

  // ---- dashes, compositing and shadows ---------------------------------

  /// The dash pattern, which the standard doubles when it is given an odd
  /// number of segments: `[5]` means five on and five off.
  setLineDash(segments: number[]): void {
    const odd = segments.length % 2 === 1;
    const out = new Float64Array(odd ? segments.length * 2 : segments.length);
    for (let i = 0; i < out.length; i++) {
      const value = segments[i % segments.length]!;
      // A negative or infinite segment leaves the pattern alone, rather than
      // drawing something the standard does not describe.
      if (!(value >= 0) || !Number.isFinite(value)) return;
      out[i] = value;
    }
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

  get globalCompositeOperation(): GlobalCompositeOperation { return this._composite; }
  set globalCompositeOperation(value: GlobalCompositeOperation) {
    const mode = COMPOSITE[value];
    if (mode === undefined) return;
    this._composite = value;
    raw.setComposite(this._handle, mode);
  }

  get shadowColor(): string {
    return "#" + (this._shadowColour & 0xffffff).toString(16).padStart(6, "0");
  }
  set shadowColor(value: string) {
    const parsed = colour(value);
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

  /// Everything back as it started: the pixels, the state and the path.
  reset(): void {
    raw.reset(this._handle);
    this._fill = 0xff000000;
    this._stroke = 0xff000000;
    this._lineWidth = 1;
    this._font = "10px sans-serif";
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
    this._lang = "";
    // The defaults go back onto the canvas as well as into the fields, the
    // same way a new context puts them there.
    this._retarget(this._handle);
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

  /// The six text properties the shaper reads, as one crossing: a page sets
  /// these far more often than it draws.
  private _textStyle(): void {
    raw.setTextStyle(this._handle,
      cssLength(this._letterSpacing) || 0,
      cssLength(this._wordSpacing) || 0,
      this._direction === "rtl" ? 1 : 0,
      this._kerning === "none" ? 0 : 1,
      CAPS[this._caps] ?? 0,
      RENDERING[this._rendering] ?? 0);
  }

  get letterSpacing(): string { return this._letterSpacing; }
  set letterSpacing(value: string) {
    if (Number.isNaN(cssLength(value))) return;
    this._letterSpacing = value;
    this._textStyle();
  }

  get wordSpacing(): string { return this._wordSpacing; }
  set wordSpacing(value: string) {
    if (Number.isNaN(cssLength(value))) return;
    this._wordSpacing = value;
    this._textStyle();
  }

  get direction(): CanvasDirection { return this._direction; }
  set direction(value: CanvasDirection) {
    this._direction = value;
    this._textStyle();
  }

  get fontKerning(): CanvasFontKerning { return this._kerning; }
  set fontKerning(value: CanvasFontKerning) {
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
    const width = STRETCH[value];
    if (width === undefined) return;
    this._stretch = value;
    const parsed = parseFont(this._font);
    raw.setFont(this._handle, parsed.family, parsed.size, width);
  }

  get lang(): string { return this._lang; }
  set lang(value: string) {
    this._lang = value;
    raw.setLang(this._handle, value);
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

  /// Never, here: the device is the program's own and nothing takes it away.
  isContextLost(): boolean { return false; }

  // ---- gradients and patterns ------------------------------------------

  createLinearGradient(x0: number, y0: number, x1: number, y1: number): CanvasGradient {
    return new CanvasGradient(raw.gradient(0, new Float64Array([x0, y0, x1, y1])));
  }

  createRadialGradient(x0: number, y0: number, r0: number, x1: number, y1: number,
      r1: number): CanvasGradient {
    if (r0 < 0 || r1 < 0) throw new Error("IndexSizeError: a gradient radius is negative");
    return new CanvasGradient(raw.gradient(1, new Float64Array([x0, y0, r0, x1, y1, r1])));
  }

  createConicGradient(startAngle: number, x: number, y: number): CanvasGradient {
    return new CanvasGradient(raw.gradient(2, new Float64Array([startAngle, x, y])));
  }

  createPattern(image: ImageBitmap, repetition: string): CanvasPattern | null {
    const mode = REPEAT[repetition === "" ? "repeat" : repetition];
    if (mode === undefined) throw new Error("SyntaxError: " + repetition + " is not a repetition");
    return new CanvasPattern(raw.pattern(image._handle, mode));
  }

  // ---- images and their pixels -----------------------------------------

  drawImage(image: ImageBitmap, a: number, b: number, c?: number, d?: number,
      e?: number, f?: number, g?: number, h?: number): void {
    const sourceWidth = image.width, sourceHeight = image.height;
    if (e === undefined) {
      // Three arguments place it, five scale it; either way the whole image
      // is the source.
      const dw = c === undefined ? sourceWidth : c;
      const dh = d === undefined ? sourceHeight : d;
      raw.drawImage(this._handle, image._handle, 0, 0, sourceWidth, sourceHeight, a, b, dw, dh);
      return;
    }
    raw.drawImage(this._handle, image._handle, a, b, c ?? 0, d ?? 0, e, f ?? 0, g ?? 0, h ?? 0);
  }

  createImageData(widthOrData: number | ImageData, height?: number): ImageData {
    if (typeof widthOrData === "number") return new ImageData(widthOrData, height ?? 0);
    return new ImageData(widthOrData.width, widthOrData.height);
  }

  /// The pixels under a rectangle, which waits for the device.
  ///
  /// The standard makes this synchronous and Dawn cannot map a buffer
  /// synchronously, so the runtime queues the read and pumps until it lands.
  /// A frame loop that calls this stalls, in a browser as much as here.
  getImageData(sx: number, sy: number, sw: number, sh: number): ImageData {
    if (sw === 0 || sh === 0) throw new Error("IndexSizeError: that rectangle is empty");
    const width = Math.abs(sw), height = Math.abs(sh);
    const data = new ImageData(width, height);
    const x = sw < 0 ? sx + sw : sx;
    const y = sh < 0 ? sy + sh : sy;
    if (raw.readPixels(this._handle, x, y, width, height, data.data) === 0) {
      throw new Error("OperationError: the device could not read those pixels back");
    }
    return data;
  }

  putImageData(data: ImageData, dx: number, dy: number, dirtyX: number = 0, dirtyY: number = 0,
      dirtyWidth: number = data.width, dirtyHeight: number = data.height): void {
    const image = raw.imagePixels(data.data, data.width, data.height);
    raw.putPixels(this._handle, image, dx, dy, dirtyX, dirtyY, dirtyWidth, dirtyHeight);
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

/// What the standard's `TextMetrics` carries, filled by one call rather than
/// by nine: the shim writes the seven numbers into this array and the
/// getters read them, so asking for every one of them costs one crossing.
export class TextMetrics {
  constructor(private readonly _m: Float64Array) {}
  get width(): number { return this._m[0]!; }
  get actualBoundingBoxLeft(): number { return this._m[1]!; }
  get actualBoundingBoxRight(): number { return this._m[2]!; }
  get fontBoundingBoxAscent(): number { return this._m[3]!; }
  get fontBoundingBoxDescent(): number { return this._m[4]!; }
  get actualBoundingBoxAscent(): number { return this._m[5]!; }
  get actualBoundingBoxDescent(): number { return this._m[6]!; }
}

export type CanvasFillRule = "nonzero" | "evenodd";
export type CanvasLineCap = "butt" | "round" | "square";
export type CanvasLineJoin = "miter" | "round" | "bevel";
export type CanvasTextAlign = "start" | "end" | "left" | "right" | "center";
export type CanvasTextBaseline = "top" | "hanging" | "middle" | "alphabetic"
  | "ideographic" | "bottom";

/// A path a program builds and keeps, which every path member also accepts
/// in place of the context's own.
export class Path2D {
  constructor(readonly _handle: SkiaValue = raw.path()) {}

  moveTo(x: number, y: number): void { raw.moveTo(null, this._handle, x, y); }
  lineTo(x: number, y: number): void { raw.lineTo(null, this._handle, x, y); }
  quadraticCurveTo(cx: number, cy: number, x: number, y: number): void {
    raw.quadTo(null, this._handle, cx, cy, x, y);
  }
  bezierCurveTo(c1x: number, c1y: number, c2x: number, c2y: number, x: number, y: number): void {
    raw.cubicTo(null, this._handle, c1x, c1y, c2x, c2y, x, y);
  }
  arcTo(x1: number, y1: number, x2: number, y2: number, radius: number): void {
    raw.arcTo(null, this._handle, x1, y1, x2, y2, radius);
  }
  arc(x: number, y: number, radius: number, start: number, end: number,
      counterclockwise: boolean = false): void {
    raw.arc(null, this._handle, x, y, radius, start, end, counterclockwise);
  }
  ellipse(x: number, y: number, radiusX: number, radiusY: number, rotation: number,
      start: number, end: number, counterclockwise: boolean = false): void {
    raw.ellipse(null, this._handle, x, y, radiusX, radiusY, rotation, start, end,
      counterclockwise);
  }
  rect(x: number, y: number, width: number, height: number): void {
    raw.pathRect(null, this._handle, x, y, width, height);
  }
  roundRect(x: number, y: number, width: number, height: number, radii: number = 0): void {
    raw.pathRoundRect(null, this._handle, x, y, width, height, radii);
  }
  closePath(): void { raw.closePath(null, this._handle); }
  addPath(path: Path2D): void { raw.addPath(null, this._handle, path._handle); }
}

/// A gradient, which the standard lets a program keep and go on adding
/// stops to after it has drawn with it: the shader is built on use and
/// thrown away again by every `addColorStop`.
export class CanvasGradient {
  constructor(readonly _handle: SkiaValue) {}

  addColorStop(offset: number, value: string): void {
    if (!(offset >= 0) || !(offset <= 1)) {
      throw new Error("IndexSizeError: a colour stop sits between 0 and 1");
    }
    const parsed = colour(value);
    if (parsed < 0) throw new Error("SyntaxError: " + value + " is not a colour");
    raw.addStop(this._handle, offset, parsed);
  }
}

/// An image repeated across whatever it fills.
export class CanvasPattern {
  constructor(readonly _handle: SkiaValue) {}
}

/// A decoded image, which `drawImage` draws and `createPattern` repeats.
export class ImageBitmap {
  constructor(readonly _handle: SkiaValue) {}
  get width(): number { return raw.imageWidth(this._handle); }
  get height(): number { return raw.imageHeight(this._handle); }
  /// Nothing to release: the image is counted like every other handle and
  /// goes when the last reference does. The member is here because the
  /// standard has it and a program written for a browser calls it.
  close(): void {}
}

/// Pixels a program owns, in the standard's order and unpremultiplied.
export class ImageData {
  readonly data: Uint8ClampedArray;
  readonly width: number;
  readonly height: number;
  readonly colorSpace: PredefinedColorSpace = "srgb";

  constructor(widthOrData: number | Uint8ClampedArray, widthOrHeight: number, height?: number) {
    if (typeof widthOrData === "number") {
      if (widthOrData <= 0 || widthOrHeight <= 0) {
        throw new Error("IndexSizeError: an ImageData has a positive size");
      }
      this.width = widthOrData;
      this.height = widthOrHeight;
      this.data = new Uint8ClampedArray(widthOrData * widthOrHeight * 4);
      return;
    }
    if (widthOrHeight <= 0) throw new Error("IndexSizeError: an ImageData has a positive width");
    const rows = height === undefined ? widthOrData.length / 4 / widthOrHeight : height;
    if (!Number.isInteger(rows) || rows <= 0 || widthOrData.length !== widthOrHeight * rows * 4) {
      throw new Error("InvalidStateError: those bytes do not fill that rectangle");
    }
    this.width = widthOrHeight;
    this.height = rows;
    this.data = widthOrData;
  }
}

/// A 2D affine, which is what `getTransform` answers and `setTransform`
/// also takes. Only the 2D half is here, because only the 2D half is what a
/// canvas has: the other ten numbers of a `DOMMatrix` describe a projection
/// no member of this surface can produce.
export class DOMMatrix {
  a = 1; b = 0; c = 0; d = 1; e = 0; f = 0;

  constructor(init?: number[]) {
    if (init !== undefined && init.length >= 6) {
      this.a = init[0]!; this.b = init[1]!; this.c = init[2]!;
      this.d = init[3]!; this.e = init[4]!; this.f = init[5]!;
    }
  }

  get m11(): number { return this.a; }
  get m12(): number { return this.b; }
  get m21(): number { return this.c; }
  get m22(): number { return this.d; }
  get m41(): number { return this.e; }
  get m42(): number { return this.f; }
  get is2D(): boolean { return true; }
  get isIdentity(): boolean {
    return this.a === 1 && this.b === 0 && this.c === 0 && this.d === 1
      && this.e === 0 && this.f === 0;
  }

  multiply(other: DOMMatrix): DOMMatrix {
    return new DOMMatrix([
      this.a * other.a + this.c * other.b,
      this.b * other.a + this.d * other.b,
      this.a * other.c + this.c * other.d,
      this.b * other.c + this.d * other.d,
      this.a * other.e + this.c * other.f + this.e,
      this.b * other.e + this.d * other.f + this.f,
    ]);
  }

  translate(x: number, y: number): DOMMatrix {
    return this.multiply(new DOMMatrix([1, 0, 0, 1, x, y]));
  }

  scale(x: number, y: number = x): DOMMatrix {
    return this.multiply(new DOMMatrix([x, 0, 0, y, 0, 0]));
  }

  rotate(degrees: number): DOMMatrix {
    const r = degrees * Math.PI / 180;
    const cos = Math.cos(r), sin = Math.sin(r);
    return this.multiply(new DOMMatrix([cos, sin, -sin, cos, 0, 0]));
  }

  /// The matrix that undoes this one, or one of `NaN` where there is none,
  /// which is what the standard answers for a singular transform.
  inverse(): DOMMatrix {
    const det = this.a * this.d - this.b * this.c;
    if (det === 0) return new DOMMatrix([NaN, NaN, NaN, NaN, NaN, NaN]);
    return new DOMMatrix([
      this.d / det, -this.b / det, -this.c / det, this.a / det,
      (this.c * this.f - this.d * this.e) / det,
      (this.b * this.e - this.a * this.f) / det,
    ]);
  }

  toString(): string {
    return "matrix(" + this.a + ", " + this.b + ", " + this.c + ", " + this.d
      + ", " + this.e + ", " + this.f + ")";
  }
}

/// A decoded image, from the bytes of a file or from pixels a program made.
/// PNG, JPEG and WebP are what this build decodes.
export async function createImageBitmap(source: Blob | ImageData): Promise<ImageBitmap> {
  if (source instanceof ImageData) {
    return new ImageBitmap(raw.imagePixels(source.data, source.width, source.height));
  }
  return new ImageBitmap(raw.image(await source.bytes()));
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
    const close = text.indexOf(")", open);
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
      const blur = parts.length > 2 ? length(parts[2]!) : 0;
      const tint = parts.length > 3 ? colour(parts.slice(3).join(" ")) : 0xff000000;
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
  if (text.endsWith("rad")) return n;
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

export type PredefinedColorSpace = "srgb" | "display-p3";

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

const ALIGN: Record<string, number> = { start: 0, left: 0, end: 1, right: 1, center: 2 };
const BASELINE: Record<string, number> = {
  top: 0, hanging: 0, middle: 1, bottom: 2, ideographic: 2, alphabetic: 3,
};
const CAP: Record<string, number> = { butt: 0, round: 1, square: 2 };
const JOIN: Record<string, number> = { miter: 0, round: 1, bevel: 2 };

/// A window's 2D context, and the WebGPU context under it.
///
/// The frame is `begin()`, draw, `present()`: a canvas is made over the
/// texture the swapchain handed out, and the same swapchain presents it.
export class CanvasSurface {
  private _skia: SkiaValue;
  private _context: GPUCanvasContext;
  private _texture: GPUTexture | null = null;
  private _2d: CanvasRenderingContext2D | null = null;

  constructor(context: GPUCanvasContext, device: GPUDevice) {
    this._context = context;
    this._skia = raw.context(device._handle);
  }

  get fontFamilies(): number { return raw.families(this._skia); }

  /// The canvas for this frame, and the same context object every time.
  ///
  /// A page's `getContext("2d")` answers one object for the life of the
  /// canvas and its state survives every frame, so the context here is made
  /// once and pointed at the frame's own surface.
  begin(width: number, height: number): CanvasRenderingContext2D {
    this._texture = this._context.getCurrentTexture();
    const surface = raw.surface(this._skia, this._texture._handle, width, height);
    if (this._2d === null) this._2d = new CanvasRenderingContext2D(surface);
    else this._2d._retarget(surface);
    return this._2d;
  }

  present(): void {
    raw.flush(this._skia);
    this._texture = null;
  }

  /// Every wrapped texture let go, which a resize needs: the swapchain made
  /// new ones and the cached wraps name nothing.
  resized(): void { raw.forgetTextures(this._skia); }
}

/// The 2D context of a window, with the WebGPU surface under it configured
/// to be drawn into rather than rendered to by a pipeline.
export async function getContext(window: Window): Promise<CanvasSurface> {
  const adapter = await gpu.requestAdapter();
  if (adapter === null) throw new Error("no WebGPU adapter, and Canvas 2D draws through one");
  const device = await adapter.requestDevice({ label: "canvas" });
  const context = gpu.getContext(window);
  context.configure({
    device,
    format: gpu.getPreferredCanvasFormat(),
    // Skia renders into it and a program may sample it, which is the usage
    // a page's canvas has too.
    usage: GPUTextureUsage.RENDER_ATTACHMENT | GPUTextureUsage.TEXTURE_BINDING,
    alphaMode: "opaque",
  });
  return new CanvasSurface(context, device);
}
