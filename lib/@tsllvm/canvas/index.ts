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

  constructor(readonly _handle: SkiaValue) {}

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
    return new TextMetrics(raw.measureText(this._handle, text));
  }

  save(): void { raw.save(this._handle); }
  restore(): void { raw.restore(this._handle); }
  translate(x: number, y: number): void { raw.translate(this._handle, x, y); }
  rotate(angle: number): void { raw.rotate(this._handle, angle); }
  scale(x: number, y: number): void { raw.scale(this._handle, x, y); }

  // Beyond the standard, and named so: a circle is an arc there, and the
  // path machinery an arc needs is not built yet.
  fillCircle(x: number, y: number, radius: number): void {
    raw.fillCircle(this._handle, x, y, radius);
  }

  fillRoundRect(x: number, y: number, width: number, height: number, radius: number): void {
    raw.fillRoundRect(this._handle, x, y, width, height, radius);
  }
}

export class TextMetrics {
  constructor(readonly width: number) {}
}

/// A window's 2D context, and the WebGPU context under it.
///
/// The frame is `begin()`, draw, `present()`: a canvas is made over the
/// texture the swapchain handed out, and the same swapchain presents it.
export class CanvasSurface {
  private _skia: SkiaValue;
  private _context: GPUCanvasContext;
  private _texture: GPUTexture | null = null;

  constructor(context: GPUCanvasContext, device: GPUDevice) {
    this._context = context;
    this._skia = raw.context(device._handle);
  }

  get fontFamilies(): number { return raw.families(this._skia); }

  begin(width: number, height: number): CanvasRenderingContext2D {
    this._texture = this._context.getCurrentTexture();
    return new CanvasRenderingContext2D(
      raw.surface(this._skia, this._texture._handle, width, height));
  }

  present(): void {
    raw.flush(this._skia);
    this._texture = null;
  }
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
