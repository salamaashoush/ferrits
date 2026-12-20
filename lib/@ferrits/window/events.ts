// Standard W3C Web Input Event classes (`UIEvent`, `KeyboardEvent`,
// `MouseEvent`, `PointerEvent`, `WheelEvent`, `FocusEvent`, `GamepadEvent`)
// and `toDOMEvent(WindowEvent)` adapter for native `ferrits:window` apps.

import type { WindowEvent } from "./index.ts";
import type { Gamepad } from "./gamepad.ts";

export interface UIEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  detail?: number;
}

export class UIEvent extends Event {
  readonly detail: number;

  constructor(type: string, init: UIEventInit = {}) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable, composed: init.composed });
    this.detail = init.detail ?? 0;
  }
}

export interface EventModifierInit extends UIEventInit {
  ctrlKey?: boolean;
  shiftKey?: boolean;
  altKey?: boolean;
  metaKey?: boolean;
  modifierCapsLock?: boolean;
  modifierNumLock?: boolean;
}

export interface KeyboardEventInit extends EventModifierInit {
  key?: string;
  code?: string;
  location?: number;
  repeat?: boolean;
  isComposing?: boolean;
}

export class KeyboardEvent extends UIEvent {
  static readonly DOM_KEY_LOCATION_STANDARD = 0;
  static readonly DOM_KEY_LOCATION_LEFT = 1;
  static readonly DOM_KEY_LOCATION_RIGHT = 2;
  static readonly DOM_KEY_LOCATION_NUMPAD = 3;

  readonly key: string;
  readonly code: string;
  readonly location: number;
  readonly repeat: boolean;
  readonly isComposing: boolean;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
  private readonly _capsLock: boolean;
  private readonly _numLock: boolean;

  constructor(type: string, init: KeyboardEventInit = {}) {
    super(type, init);
    this.key = init.key ?? "";
    this.code = init.code ?? "";
    this.location = init.location ?? 0;
    this.repeat = init.repeat ?? false;
    this.isComposing = init.isComposing ?? false;
    this.ctrlKey = init.ctrlKey ?? false;
    this.shiftKey = init.shiftKey ?? false;
    this.altKey = init.altKey ?? false;
    this.metaKey = init.metaKey ?? false;
    this._capsLock = init.modifierCapsLock ?? false;
    this._numLock = init.modifierNumLock ?? false;
  }

  getModifierState(keyArg: string): boolean {
    if (keyArg === "Control") return this.ctrlKey;
    if (keyArg === "Shift") return this.shiftKey;
    if (keyArg === "Alt") return this.altKey;
    if (keyArg === "Meta") return this.metaKey;
    if (keyArg === "CapsLock") return this._capsLock;
    if (keyArg === "NumLock") return this._numLock;
    return false;
  }
}

export interface MouseEventInit extends EventModifierInit {
  screenX?: number;
  screenY?: number;
  clientX?: number;
  clientY?: number;
  movementX?: number;
  movementY?: number;
  button?: number;
  buttons?: number;
}

export class MouseEvent extends UIEvent {
  readonly screenX: number;
  readonly screenY: number;
  readonly clientX: number;
  readonly clientY: number;
  readonly movementX: number;
  readonly movementY: number;
  readonly button: number;
  readonly buttons: number;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
  private readonly _capsLock: boolean;
  private readonly _numLock: boolean;

  constructor(type: string, init: MouseEventInit = {}) {
    super(type, init);
    this.screenX = init.screenX ?? init.clientX ?? 0;
    this.screenY = init.screenY ?? init.clientY ?? 0;
    this.clientX = init.clientX ?? 0;
    this.clientY = init.clientY ?? 0;
    this.movementX = init.movementX ?? 0;
    this.movementY = init.movementY ?? 0;
    this.button = init.button ?? 0;
    this.buttons = init.buttons ?? 0;
    this.ctrlKey = init.ctrlKey ?? false;
    this.shiftKey = init.shiftKey ?? false;
    this.altKey = init.altKey ?? false;
    this.metaKey = init.metaKey ?? false;
    this._capsLock = init.modifierCapsLock ?? false;
    this._numLock = init.modifierNumLock ?? false;
  }

  get offsetX(): number { return this.clientX; }
  get offsetY(): number { return this.clientY; }
  get pageX(): number { return this.clientX; }
  get pageY(): number { return this.clientY; }
  get x(): number { return this.clientX; }
  get y(): number { return this.clientY; }

  getModifierState(keyArg: string): boolean {
    if (keyArg === "Control") return this.ctrlKey;
    if (keyArg === "Shift") return this.shiftKey;
    if (keyArg === "Alt") return this.altKey;
    if (keyArg === "Meta") return this.metaKey;
    if (keyArg === "CapsLock") return this._capsLock;
    if (keyArg === "NumLock") return this._numLock;
    return false;
  }
}

export interface PointerEventInit extends MouseEventInit {
  pointerId?: number;
  width?: number;
  height?: number;
  pressure?: number;
  tangentialPressure?: number;
  tiltX?: number;
  tiltY?: number;
  twist?: number;
  pointerType?: string;
  isPrimary?: boolean;
}

export class PointerEvent extends MouseEvent {
  readonly pointerId: number;
  readonly width: number;
  readonly height: number;
  readonly pressure: number;
  readonly tangentialPressure: number;
  readonly tiltX: number;
  readonly tiltY: number;
  readonly twist: number;
  readonly pointerType: string;
  readonly isPrimary: boolean;

  constructor(type: string, init: PointerEventInit = {}) {
    super(type, init);
    this.pointerId = init.pointerId ?? 0;
    this.width = init.width ?? 1;
    this.height = init.height ?? 1;
    this.pressure = init.pressure ?? 0;
    this.tangentialPressure = init.tangentialPressure ?? 0;
    this.tiltX = init.tiltX ?? 0;
    this.tiltY = init.tiltY ?? 0;
    this.twist = init.twist ?? 0;
    this.pointerType = init.pointerType ?? "mouse";
    this.isPrimary = init.isPrimary ?? true;
  }

  getCoalescedEvents(): PointerEvent[] {
    return [this];
  }
}

export interface WheelEventInit extends MouseEventInit {
  deltaX?: number;
  deltaY?: number;
  deltaZ?: number;
  deltaMode?: number;
}

export class WheelEvent extends MouseEvent {
  static readonly DOM_DELTA_PIXEL = 0;
  static readonly DOM_DELTA_LINE = 1;
  static readonly DOM_DELTA_PAGE = 2;

  readonly deltaX: number;
  readonly deltaY: number;
  readonly deltaZ: number;
  readonly deltaMode: number;

  constructor(type: string, init: WheelEventInit = {}) {
    super(type, init);
    this.deltaX = init.deltaX ?? 0;
    this.deltaY = init.deltaY ?? 0;
    this.deltaZ = init.deltaZ ?? 0;
    this.deltaMode = init.deltaMode ?? 0;
  }
}

export interface FocusEventInit extends UIEventInit {}

export class FocusEvent extends UIEvent {
  constructor(type: string, init: FocusEventInit = {}) {
    super(type, init);
  }
}

export interface GamepadEventInit {
  bubbles?: boolean;
  cancelable?: boolean;
  composed?: boolean;
  gamepad: Gamepad;
}

export class GamepadEvent extends Event {
  readonly gamepad: Gamepad;

  constructor(type: string, init: GamepadEventInit) {
    super(type, { bubbles: init.bubbles, cancelable: init.cancelable, composed: init.composed });
    this.gamepad = init.gamepad;
  }
}

function modsOf(bits: number): EventModifierInit {
  return {
    shiftKey: (bits & 1) !== 0,
    ctrlKey: (bits & 2) !== 0,
    altKey: (bits & 4) !== 0,
    metaKey: (bits & 8) !== 0,
    modifierCapsLock: (bits & 16) !== 0,
    modifierNumLock: (bits & 32) !== 0,
  };
}

/// Converts a native SDL3 `WindowEvent` into its corresponding standard W3C
/// DOM Event (`KeyboardEvent`, `PointerEvent`, `WheelEvent`, `FocusEvent`, or
/// `Event`) for interoperability with browser-oriented game engines & UI code.
export function toDOMEvent(ev: WindowEvent): Event {
  const mods = modsOf(ev.modifiers);
  if (ev.type === "keyDown" || ev.type === "keyUp") {
    return new KeyboardEvent(ev.type === "keyDown" ? "keydown" : "keyup", {
      ...mods,
      key: ev.key,
      code: ev.code,
      repeat: ev.repeat,
      bubbles: true,
      cancelable: true,
    });
  }
  if (
    ev.type === "pointerMove" ||
    ev.type === "pointerDown" ||
    ev.type === "pointerUp" ||
    ev.type === "pointerEnter" ||
    ev.type === "pointerLeave"
  ) {
    const domType = ev.type === "pointerMove" ? "pointermove"
      : ev.type === "pointerDown" ? "pointerdown"
      : ev.type === "pointerUp" ? "pointerup"
      : ev.type === "pointerEnter" ? "pointerenter"
      : "pointerleave";
    return new PointerEvent(domType, {
      ...mods,
      clientX: ev.x,
      clientY: ev.y,
      movementX: ev.deltaX,
      movementY: ev.deltaY,
      button: ev.button,
      buttons: ev.buttons,
      pointerId: Number(ev.pointerId),
      pressure: ev.pressure,
      bubbles: domType !== "pointerenter" && domType !== "pointerleave",
      cancelable: true,
    });
  }
  if (ev.type === "wheel") {
    const mode = ev.deltaUnit === "line" ? WheelEvent.DOM_DELTA_LINE
      : ev.deltaUnit === "page" ? WheelEvent.DOM_DELTA_PAGE
      : WheelEvent.DOM_DELTA_PIXEL;
    return new WheelEvent("wheel", {
      ...mods,
      clientX: ev.x,
      clientY: ev.y,
      deltaX: ev.deltaX,
      deltaY: ev.deltaY,
      deltaMode: mode,
      bubbles: true,
      cancelable: true,
    });
  }
  if (ev.type === "focus" || ev.type === "blur") {
    return new FocusEvent(ev.type, { bubbles: false, cancelable: false });
  }
  return new Event(ev.type.toLowerCase(), { bubbles: true, cancelable: true });
}
