// The window, as one object.
//
// raylib spells this as forty free functions with `Window` in the name, which
// is what a C API has to do. Here it is an object with properties: `window.width`
// rather than `GetScreenWidth()`, `window.title = "..."` rather than
// `SetWindowTitle`, and `window.fullscreen = true` rather than a toggle whose
// direction you have to already know.

import * as raw from "./raw/core";
import { rlDrawRenderBatchActive } from "./raw/gl";
import { Vector2 } from "@ferrits/math/linear";
import { setFps } from "./loop";
import { Image } from "./raw/types";

/// What a window can be asked for before it exists. Every flag here has to be
/// set before the window is created, which is why they are a bag handed to
/// `open` rather than properties set afterwards.
export interface WindowOptions {
  /// Wait for the display before presenting a frame. Off by default here, and
  /// that is deliberate: with it on the driver blocks inside `endDrawing` and
  /// nothing else on the event loop runs during the wait. `ferrits:raylib` paces
  /// frames against the monitor's refresh rate itself and keeps the loop
  /// running; see `./loop.ts`. Turn it on where tearing matters more than
  /// what a socket's latency is during a frame.
  vsync?: boolean;
  resizable?: boolean;
  undecorated?: boolean;
  transparent?: boolean;
  alwaysOnTop?: boolean;
  /// Four-sample multisampling, which is what takes the stairs off a diagonal.
  msaa?: boolean;
  /// Render at the display's real pixel density rather than at its logical
  /// size. On a 4K screen at 200% this is the difference between crisp and not.
  highDpi?: boolean;
  fullscreen?: boolean;
  /// Frames per second. Leave it out for the monitor's own refresh rate, which
  /// is the default, or give `0` for uncapped. This is `./loop.ts`'s pacing and
  /// not raylib's `SetTargetFPS`, which sleeps inside the driver where the
  /// event loop cannot be pumped.
  fps?: number;
}

const FLAG_FULLSCREEN = 2;
const FLAG_RESIZABLE = 4;
const FLAG_UNDECORATED = 8;
const FLAG_TRANSPARENT = 16;
const FLAG_MSAA = 32;
const FLAG_VSYNC = 64;
const FLAG_TOPMOST = 4096;
const FLAG_HIGHDPI = 8192;

class WindowApi {
  /// Opens it. Throws where there is no display or no OpenGL 3.3 context,
  /// rather than handing back a window that is not there and failing at the
  /// first draw.
  open(width: number, height: number, title: string, opts: WindowOptions = {}): void {
    let flags = 0;
    if (opts.vsync === true) flags |= FLAG_VSYNC;
    if (opts.resizable === true) flags |= FLAG_RESIZABLE;
    if (opts.undecorated === true) flags |= FLAG_UNDECORATED;
    if (opts.transparent === true) flags |= FLAG_TRANSPARENT;
    if (opts.alwaysOnTop === true) flags |= FLAG_TOPMOST;
    if (opts.msaa === true) flags |= FLAG_MSAA;
    if (opts.highDpi === true) flags |= FLAG_HIGHDPI;
    if (opts.fullscreen === true) flags |= FLAG_FULLSCREEN;
    if (flags !== 0) raw.setConfigFlags(flags);
    raw.initWindow(width, height, title);
    if (opts.fps !== undefined) setFps(opts.fps);
  }

  close(): void { raw.closeWindow(); }

  /// Whether a window is open at all. raylib's `windowShouldClose` answers
  /// `true` before one is, so a loop written against that alone exits before it
  /// starts; this is the question to ask first.
  get isOpen(): boolean { return raw.isWindowOpen(); }
  /// Whether the user has asked to close it, by the button or by Escape.
  get shouldClose(): boolean { return raw.windowShouldClose(); }

  get width(): number { return raw.getScreenWidth(); }
  get height(): number { return raw.getScreenHeight(); }
  get size(): Vector2 { return new Vector2(raw.getScreenWidth(), raw.getScreenHeight()); }
  /// The centre, which is where a menu or a game-over banner goes.
  get centre(): Vector2 {
    return new Vector2(raw.getScreenWidth() / 2, raw.getScreenHeight() / 2);
  }

  /// The size the framebuffer really is, which differs from `size` on a
  /// high-density display: a 900-point window is 1800 pixels at 200%.
  get pixelSize(): Vector2 {
    return new Vector2(raw.getRenderWidth(), raw.getRenderHeight());
  }
  get scale(): Vector2 { return raw.getWindowScaleDPI(); }

  set title(v: string) { raw.setWindowTitle(v); }
  set position(v: Vector2) { raw.setWindowPosition(v.x, v.y); }
  get position(): Vector2 { return raw.getWindowPosition(); }
  set icon(image: Image) { raw.setWindowIcon(image); }
  set opacity(v: number) { raw.setWindowOpacity(v); }
  setMinSize(width: number, height: number): void { raw.setWindowMinSize(width, height); }
  setMaxSize(width: number, height: number): void { raw.setWindowMaxSize(width, height); }
  resize(width: number, height: number): void { raw.setWindowSize(width, height); }

  get focused(): boolean { return raw.isWindowFocused(); }
  get resized(): boolean { return raw.isWindowResized(); }
  get minimised(): boolean { return raw.isWindowMinimized(); }
  get maximised(): boolean { return raw.isWindowMaximized(); }
  get hidden(): boolean { return raw.isWindowHidden(); }

  get fullscreen(): boolean { return raw.isWindowFullscreen(); }
  set fullscreen(v: boolean) {
    if (v !== raw.isWindowFullscreen()) raw.toggleFullscreen();
  }
  /// Fullscreen without changing the display mode, which is what alt-tabbing
  /// out of a game should not have to renegotiate.
  toggleBorderless(): void { raw.toggleBorderlessWindowed(); }

  minimise(): void { raw.minimizeWindow(); }
  maximise(): void { raw.maximizeWindow(); }
  restore(): void { raw.restoreWindow(); }
  focus(): void { raw.setWindowFocused(); }
  /// Put it in the middle of the monitor it is on.
  centreOnScreen(): void {
    const m = raw.getCurrentMonitor();
    raw.setWindowPosition(
      Math.round((raw.getMonitorWidth(m) - raw.getScreenWidth()) / 2),
      Math.round((raw.getMonitorHeight(m) - raw.getScreenHeight()) / 2),
    );
  }

  /// The monitor this window is on: its size in pixels and millimetres, its
  /// refresh rate, and the name the desktop gives it.
  get monitor(): MonitorInfo {
    const m = raw.getCurrentMonitor();
    return new MonitorInfo(m);
  }
  get monitorCount(): number { return raw.getMonitorCount(); }
  monitorAt(index: number): MonitorInfo { return new MonitorInfo(index); }

  get clipboard(): string { return raw.getClipboardText(); }
  set clipboard(v: string) { raw.setClipboardText(v); }

  /// The files dropped on the window this frame, or an empty list. Strings
  /// this runtime owns, so there is nothing to unload afterwards.
  get droppedFiles(): string[] {
    return raw.isFileDropped() ? raw.loadDroppedFiles() : [];
  }

  /// A PNG of what is on screen, written where you say.
  ///
  /// The batch is flushed first. rlgl holds draw calls until `endDrawing`
  /// submits them, so a screenshot taken from inside a frame -- which is the
  /// only place a program has anything to say about when to take one -- saw
  /// the background colour and nothing else.
  screenshot(path: string): void {
    rlDrawRenderBatchActive();
    raw.takeScreenshot(path);
  }
}

export class MonitorInfo {
  readonly index: number;
  constructor(index: number) { this.index = index; }
  get name(): string { return raw.getMonitorName(this.index); }
  get width(): number { return raw.getMonitorWidth(this.index); }
  get height(): number { return raw.getMonitorHeight(this.index); }
  get size(): Vector2 { return new Vector2(this.width, this.height); }
  /// How fast this display can present, which is what `./loop.ts` paces to
  /// when nothing has asked for a different rate.
  get refreshRate(): number { return raw.getMonitorRefreshRate(this.index); }
  get position(): Vector2 { return raw.getMonitorPosition(this.index); }
  /// Physical size in millimetres, which with `size` is the real DPI.
  get physicalSize(): Vector2 {
    return new Vector2(
      raw.getMonitorPhysicalWidth(this.index),
      raw.getMonitorPhysicalHeight(this.index),
    );
  }
}

export const window = new WindowApi();
