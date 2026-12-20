import * as raw from "ferrits:window/raw";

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

export type WindowFrameCallback = (timeStamp: number) => void;
export type WindowEventListener = (event: WindowEvent) => void;
export interface WindowEventListenerOptions {
  once?: boolean;
  signal?: AbortSignal;
}

interface ListenerEntry {
  fn: WindowEventListener;
  once: boolean;
}

/// Coalesces consecutive `pointerMove` events from the same pointer/device
/// with matching button masks by summing `deltaX`/`deltaY` and keeping the
/// latest coordinates and timestamp.
export function coalesceWindowEvents(events: WindowEvent[]): WindowEvent[] {
  const out: WindowEvent[] = [];
  for (let i = 0; i < events.length; i++) {
    const ev = events[i]!;
    if (ev.type === "pointerMove" && out.length > 0) {
      const prev = out[out.length - 1]!;
      if (prev.type === "pointerMove" && prev.deviceId === ev.deviceId
          && prev.pointerId === ev.pointerId && prev.buttons === ev.buttons) {
        out[out.length - 1] = {
          type: ev.type,
          timeStamp: ev.timeStamp,
          windowId: ev.windowId,
          x: ev.x,
          y: ev.y,
          deltaX: prev.deltaX + ev.deltaX,
          deltaY: prev.deltaY + ev.deltaY,
          deltaUnit: ev.deltaUnit,
          width: ev.width,
          height: ev.height,
          code: ev.code,
          key: ev.key,
          text: ev.text,
          button: ev.button,
          buttons: ev.buttons,
          modifiers: ev.modifiers,
          repeat: ev.repeat,
          start: ev.start,
          length: ev.length,
          candidates: ev.candidates,
          candidateIndex: ev.candidateIndex,
          candidateHorizontal: ev.candidateHorizontal,
          pointerId: ev.pointerId,
          deviceId: ev.deviceId,
          pressure: ev.pressure,
        };
        continue;
      }
    }
    out.push(ev);
  }
  return out;
}

interface RafEntry {
  id: number;
  cb: WindowFrameCallback;
}

export class Window {
  private handle: number;
  private rafNextId = 1;
  private rafQueue: RafEntry[] = [];
  private rafPumping = false;
  private rafAbort: AbortController | null = null;
  private listeners = new Map<string, ListenerEntry[]>();
  private eventPumping = false;
  private eventAbort: AbortController | null = null;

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
  get devicePixelRatio(): number { return this.scale; }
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
  get mouseGrabbed(): boolean { return (raw.flags(this.handle) & 64) !== 0; }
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
  requestPointerLock(): Promise<void> { return this.setPointerLock(true); }
  exitPointerLock(): Promise<void> { return this.setPointerLock(false); }
  setMouseGrab(value: boolean): void { raw.action(this.handle, 12, value ? 1 : 0, 0); }
  setMinSize(width: number, height: number): void { raw.action(this.handle, 13, width, height); }
  setMaxSize(width: number, height: number): void { raw.action(this.handle, 14, width, height); }

  startTextInput(x: number, y: number, width: number, height: number, cursor: number = 0): void {
    raw.textInput(this.handle, true, x, y, width, height, cursor);
  }
  stopTextInput(): void { raw.textInput(this.handle, false, 0, 0, 0, 0, 0); }
  async readClipboard(): Promise<string> { return await raw.readClipboard(this.handle); }
  async writeClipboard(value: string): Promise<void> { await raw.writeClipboard(this.handle, value); }

  pollEvent(): WindowEvent | null { return raw.pollEvent(this.handle); }

  /// Drains all currently queued events in a single synchronous batch (zero
  /// per-event promise overhead). When `coalescePointerMove` is true (default),
  /// consecutive `pointerMove` events from the same pointer/device with equal
  /// button state are coalesced by summing `deltaX`/`deltaY` and keeping the
  /// latest coordinates and timestamp.
  drainEvents(coalescePointerMove: boolean = true): WindowEvent[] {
    const rawEvents: WindowEvent[] = [];
    for (;;) {
      const ev = raw.pollEvent(this.handle);
      if (ev === null) break;
      rawEvents.push(ev);
    }
    return coalescePointerMove ? coalesceWindowEvents(rawEvents) : rawEvents;
  }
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

  /// Vsync-aligned animation frame scheduling (standard `requestAnimationFrame`
  /// semantics over `nextFrame`, automatically stopping when the queue drains).
  requestAnimationFrame(callback: WindowFrameCallback): number {
    if (this.closed) return 0;
    const id = this.rafNextId++;
    this.rafQueue.push({ id, cb: callback });
    if (!this.rafPumping) {
      this.rafPumping = true;
      void this.pumpFrames();
    }
    return id;
  }

  cancelAnimationFrame(id: number): void {
    const queue = this.rafQueue;
    for (let i = 0; i < queue.length; i++) {
      if (queue[i]!.id === id) {
        queue.splice(i, 1);
        break;
      }
    }
    if (queue.length === 0 && this.rafAbort !== null) {
      this.rafAbort.abort();
      this.rafAbort = null;
    }
  }

  private async pumpFrames(): Promise<void> {
    try {
      while (!this.closed && this.rafQueue.length > 0) {
        const ac = new AbortController();
        this.rafAbort = ac;
        let frame: WindowFrame | null;
        try {
          frame = await this.nextFrame(ac.signal);
        } catch {
          if (this.rafAbort === ac) this.rafAbort = null;
          continue;
        }
        if (this.rafAbort === ac) this.rafAbort = null;
        if (frame === null || this.closed) break;
        const batch = this.rafQueue;
        this.rafQueue = [];
        for (let i = 0; i < batch.length; i++) {
          if (this.closed) break;
          batch[i]!.cb(frame.timeStamp);
        }
      }
    } finally {
      this.rafPumping = false;
      this.rafAbort = null;
    }
  }

  /// Standard DOM-style event listeners over the window's native event stream,
  /// supporting `{ once, signal }`.
  addEventListener(type: string, listener: WindowEventListener,
      options?: WindowEventListenerOptions): void {
    if (this.closed) return;
    const signal = options?.signal;
    if (signal !== undefined && signal.aborted) return;
    let list = this.listeners.get(type);
    if (list === undefined) {
      list = [];
      this.listeners.set(type, list);
    }
    for (let i = 0; i < list.length; i++) {
      if (list[i]!.fn === listener) return;
    }
    list.push({ fn: listener, once: options?.once === true });
    if (signal !== undefined) {
      signal.addEventListener("abort", () => {
        this.removeEventListener(type, listener);
      }, { once: true });
    }
    if (!this.eventPumping) {
      this.eventPumping = true;
      void this.pumpEvents();
    }
  }

  removeEventListener(type: string, listener: WindowEventListener): void {
    const list = this.listeners.get(type);
    if (list === undefined) return;
    for (let i = 0; i < list.length; i++) {
      if (list[i]!.fn === listener) {
        list.splice(i, 1);
        break;
      }
    }
    if (list.length === 0) this.listeners.delete(type);
    if (this.listeners.size === 0 && this.eventAbort !== null) {
      this.eventAbort.abort();
      this.eventAbort = null;
    }
  }

  private async pumpEvents(): Promise<void> {
    try {
      while (!this.closed && this.listeners.size > 0) {
        const ac = new AbortController();
        this.eventAbort = ac;
        let ev: WindowEvent | null;
        try {
          ev = await this.nextEvent(ac.signal);
        } catch {
          if (this.eventAbort === ac) this.eventAbort = null;
          continue;
        }
        if (this.eventAbort === ac) this.eventAbort = null;
        if (ev === null || this.closed) break;
        const list = this.listeners.get(ev.type);
        if (list !== undefined && list.length > 0) {
          const snapshot = list.slice();
          for (let i = 0; i < snapshot.length; i++) {
            if (this.closed) break;
            const entry = snapshot[i]!;
            if (entry.once) this.removeEventListener(ev.type, entry.fn);
            entry.fn(ev);
          }
        }
      }
    } finally {
      this.eventPumping = false;
      this.eventAbort = null;
    }
  }

  ref(): void { raw.ref(this.handle, true); }
  unref(): void { raw.ref(this.handle, false); }
  close(): void {
    this.rafQueue = [];
    if (this.rafAbort !== null) {
      this.rafAbort.abort();
      this.rafAbort = null;
    }
    this.listeners.clear();
    if (this.eventAbort !== null) {
      this.eventAbort.abort();
      this.eventAbort = null;
    }
    raw.close(this.handle);
  }
}

export {
  UIEvent,
  KeyboardEvent,
  MouseEvent,
  PointerEvent,
  WheelEvent,
  FocusEvent,
  GamepadEvent,
  toDOMEvent,
  type UIEventInit,
  type EventModifierInit,
  type KeyboardEventInit,
  type MouseEventInit,
  type PointerEventInit,
  type WheelEventInit,
  type FocusEventInit,
  type GamepadEventInit,
} from "./events.ts";
