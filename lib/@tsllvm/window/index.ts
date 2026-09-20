import * as raw from "tsllvm:window/raw";

export interface WindowOptions {
  width?: number;
  height?: number;
  title?: string;
  visible?: boolean;
  resizable?: boolean;
  highDpi?: boolean;
  decorated?: boolean;
  alwaysOnTop?: boolean;
  focusable?: boolean;
  transparent?: boolean;
  // SDL enumerates every input device udev knows about when its gamepad
  // subsystem starts, which costs more than the window does. A program that
  // wants gamepad events asks for them.
  gamepads?: boolean;
  eventIntervalMs?: number;
}

export interface WindowEvent {
  readonly type: string;
  readonly timeStamp: number;
  readonly windowId: number;
  readonly x: number;
  readonly y: number;
  readonly deltaX: number;
  readonly deltaY: number;
  readonly deltaUnit: string;
  readonly width: number;
  readonly height: number;
  readonly code: string;
  readonly key: string;
  readonly text: string;
  readonly button: number;
  readonly buttons: number;
  readonly modifiers: number;
  readonly repeat: boolean;
  readonly start: number;
  readonly length: number;
  readonly candidates: string[];
  readonly candidateIndex: number;
  readonly candidateHorizontal: boolean;
  readonly pointerId: bigint;
  readonly deviceId: bigint;
  readonly pressure: number;
}

export interface WindowFrame {
  readonly timeStamp: number;
  readonly source: string;
}

export type WindowCapability = "unavailable" | "requestable" | "restricted" | "unknown";
export type WindowCursor = "default" | "text" | "wait" | "crosshair" | "progress"
  | "nwse-resize" | "nesw-resize" | "ew-resize" | "ns-resize" | "move" | "not-allowed"
  | "pointer" | "nw-resize" | "n-resize" | "ne-resize" | "e-resize" | "se-resize"
  | "s-resize" | "sw-resize" | "w-resize" | "none";

export interface WindowCapabilities {
  readonly backend: string;
  readonly nativeWindow: boolean;
  readonly monitorEnumeration: boolean;
  readonly positioning: WindowCapability;
  readonly decorations: WindowCapability;
  readonly alwaysOnTop: WindowCapability;
  readonly minimize: WindowCapability;
  readonly maximize: WindowCapability;
  readonly opacity: WindowCapability;
  readonly fullscreen: WindowCapability;
  readonly pointerLock: WindowCapability;
  readonly clipboardRead: WindowCapability;
  readonly clipboardWrite: WindowCapability;
  readonly cursor: WindowCapability;
}

export type WindowMonitor = ReturnType<typeof raw.monitors>[number];

function capability(mask: number, field: number): WindowCapability {
  const status = (mask >>> (field * 2)) & 3;
  if (status === 0) return "unavailable";
  if (status === 1) return "requestable";
  if (status === 2) return "restricted";
  return "unknown";
}

export class Window {
  private handle: number;

  constructor(options: WindowOptions = {}) {
    let flags = 0;
    if (options.resizable !== false) flags |= 1;
    if (options.visible !== false) flags |= 2;
    if (options.highDpi !== false) flags |= 4;
    if (options.decorated === false) flags |= 8;
    if (options.alwaysOnTop === true) flags |= 16;
    if (options.focusable === false) flags |= 32;
    if (options.transparent === true) flags |= 64;
    if (options.gamepads === true) flags |= 128;
    this.handle = raw.open(options.width ?? 800, options.height ?? 600,
      options.title ?? "", flags, options.eventIntervalMs ?? 8);
  }

  get id(): number { return this.handle; }
  get closed(): boolean { return !raw.isOpen(this.handle); }
  get width(): number { return raw.dimension(this.handle, 0); }
  get height(): number { return raw.dimension(this.handle, 1); }
  get pixelWidth(): number { return raw.dimension(this.handle, 2); }
  get pixelHeight(): number { return raw.dimension(this.handle, 3); }
  get scale(): number { return raw.dimension(this.handle, 4); }
  get x(): number { return raw.dimension(this.handle, 5); }
  get y(): number { return raw.dimension(this.handle, 6); }
  get title(): string { return raw.title(this.handle); }
  set title(value: string) { raw.setTitle(this.handle, value); }
  get visible(): boolean { return (raw.flags(this.handle) & 1) !== 0; }
  get focused(): boolean { return (raw.flags(this.handle) & 2) !== 0; }
  get minimized(): boolean { return (raw.flags(this.handle) & 4) !== 0; }
  get maximized(): boolean { return (raw.flags(this.handle) & 8) !== 0; }
  get fullscreen(): boolean { return (raw.flags(this.handle) & 16) !== 0; }
  get pointerLocked(): boolean { return (raw.flags(this.handle) & 32) !== 0; }
  get cursor(): string { return raw.cursor(this.handle); }
  set cursor(value: WindowCursor) { raw.setCursor(this.handle, value); }
  get capabilities(): WindowCapabilities {
    const mask = raw.capabilities(this.handle);
    return {
      backend: raw.backend(this.handle), nativeWindow: (mask & 33554432) !== 0,
      monitorEnumeration: (mask & 16777216) !== 0,
      positioning: capability(mask, 0), decorations: capability(mask, 1),
      alwaysOnTop: capability(mask, 2), minimize: capability(mask, 3),
      maximize: capability(mask, 4), opacity: capability(mask, 5),
      fullscreen: capability(mask, 6), pointerLock: capability(mask, 7),
      clipboardRead: capability(mask, 8), clipboardWrite: capability(mask, 9),
      cursor: capability(mask, 10),
    };
  }
  monitors(): WindowMonitor[] { return raw.monitors(this.handle); }

  resize(width: number, height: number): void { raw.action(this.handle, 0, width, height); }
  show(): void { raw.action(this.handle, 1, 1, 0); }
  hide(): void { raw.action(this.handle, 1, 0, 0); }
  requestFocus(): void { raw.action(this.handle, 2, 0, 0); }
  minimize(): void { raw.action(this.handle, 3, 0, 0); }
  maximize(): void { raw.action(this.handle, 4, 0, 0); }
  restore(): void { raw.action(this.handle, 5, 0, 0); }
  setFullscreen(value: boolean): Promise<void> { return raw.mode(this.handle, 0, value); }
  setDecorated(value: boolean): void { raw.action(this.handle, 7, value ? 1 : 0, 0); }
  setAlwaysOnTop(value: boolean): void { raw.action(this.handle, 8, value ? 1 : 0, 0); }
  setPosition(x: number, y: number): void { raw.action(this.handle, 9, x, y); }
  setOpacity(value: number): void { raw.action(this.handle, 10, value, 0); }
  setPointerLock(value: boolean): Promise<void> { return raw.mode(this.handle, 1, value); }

  startTextInput(x: number, y: number, width: number, height: number, cursor: number = 0): void {
    raw.textInput(this.handle, true, x, y, width, height, cursor);
  }
  stopTextInput(): void { raw.textInput(this.handle, false, 0, 0, 0, 0, 0); }
  async readClipboard(): Promise<string> { return await raw.readClipboard(this.handle); }
  async writeClipboard(value: string): Promise<void> { await raw.writeClipboard(this.handle, value); }

  pollEvent(): WindowEvent | null { return raw.pollEvent(this.handle); }
  nextEvent(signal?: AbortSignal): Promise<WindowEvent | null> { return raw.nextEvent(this.handle, signal ?? null); }
  async *events(signal?: AbortSignal): AsyncGenerator<WindowEvent> {
    while (!this.closed) {
      const event = await this.nextEvent(signal);
      if (event === null) return;
      yield event;
    }
  }

  nextFrame(signal?: AbortSignal): Promise<WindowFrame | null> { return raw.nextFrame(this.handle, signal ?? null); }
  async *frames(signal?: AbortSignal): AsyncGenerator<WindowFrame> {
    while (!this.closed) {
      const frame = await this.nextFrame(signal);
      if (frame === null) return;
      yield frame;
    }
  }

  ref(): void { raw.ref(this.handle, true); }
  unref(): void { raw.ref(this.handle, false); }
  close(): void { raw.close(this.handle); }
}
