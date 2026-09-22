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
  _handle: SkiaValue;

  constructor(handle: SkiaValue) { this._handle = handle; }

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
    raw.setFont(handle, font.family, font.size);
  }

  get fillStyle(): string { return "#" + (this._fill & 0xffffff).toString(16).padStart(6, "0"); }
  set fillStyle(value: string) {
    const parsed = colour(value);
    if (parsed < 0) return;
    this._fill = parsed;
    raw.setFill(this._handle, parsed);
  }

  get strokeStyle(): string { return "#" + (this._stroke & 0xffffff).toString(16).padStart(6, "0"); }
  set strokeStyle(value: string) {
    const parsed = colour(value);
    if (parsed < 0) return;
    this._stroke = parsed;
    raw.setStroke(this._handle, parsed, this._lineWidth);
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
    raw.setFont(this._handle, parsed.family, parsed.size);
  }

  clearRect(x: number, y: number, width: number, height: number): void {
    // Only the whole canvas for now, which is what a frame loop asks for.
    if (x === 0 && y === 0) raw.clear(this._handle, 0x00000000);
    else {
      const was = this._fill;
      raw.setFill(this._handle, 0x00000000);
      raw.fillRect(this._handle, x, y, width, height);
      raw.setFill(this._handle, was);
    }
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
