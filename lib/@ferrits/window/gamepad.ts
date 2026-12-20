// The Gamepad API: `navigator.getGamepads()` and what it answers.
//
// A pad keeps its index from the moment it connects until it goes, and the
// `Gamepad` at that index is one object for all of that time, brought up to
// date each time `getGamepads()` is asked, which is the standard's model: the
// state a program reads is the state as of its last question. SDL3 knows the
// layout of every pad it reads, so each one is `"standard"`: four axes and
// seventeen buttons in the standard's order, and an eighteenth, the touchpad,
// on a pad that has one. `runtime/window_gamepad.c` is the reading.

import * as raw from "ferrits:window/raw";

export type GamepadMappingType = "" | "standard" | "xr-standard";
export type GamepadHapticEffectType = "dual-rumble" | "trigger-rumble";
export type GamepadHapticsResult = "complete" | "preempted";

export interface GamepadEffectParameters {
  duration?: number;
  startDelay?: number;
  strongMagnitude?: number;
  weakMagnitude?: number;
  leftTrigger?: number;
  rightTrigger?: number;
}

export interface GamepadTouch {
  readonly touchId: number;
  readonly surfaceId: number;
  readonly position: { readonly x: number; readonly y: number };
  readonly surfaceDimensions: null;
}

// Four axes, eighteen buttons at three words each, four touches at four.
const STATE_WORDS = 8 + 18 * 3 + 4 * 4;

export class GamepadButton {
  _pressed = false;
  _touched = false;
  _value = 0;

  get pressed(): boolean { return this._pressed; }
  get touched(): boolean { return this._touched; }
  get value(): number { return this._value; }
}

export class GamepadHapticActuator {
  private readonly index: number;
  private readonly supported: GamepadHapticEffectType[];
  // Which effect is playing, so one started over it can answer the first
  // `"preempted"` the way the standard says.
  private playing = 0;

  constructor(index: number) {
    this.index = index;
    const mask = raw.gamepadEffects(index);
    this.supported = [];
    if ((mask & 1) !== 0) this.supported.push("dual-rumble");
    if ((mask & 2) !== 0) this.supported.push("trigger-rumble");
  }

  get effects(): GamepadHapticEffectType[] { return this.supported; }

  playEffect(type: GamepadHapticEffectType, params: GamepadEffectParameters = {}): Promise<GamepadHapticsResult> {
    if (!this.supported.includes(type)) {
      return Promise.reject(new DOMException(`this gamepad cannot play ${type}`, "NotSupportedError"));
    }
    const duration = params.duration ?? 0;
    const delay = params.startDelay ?? 0;
    const strong = params.strongMagnitude ?? 0;
    const weak = params.weakMagnitude ?? 0;
    const left = params.leftTrigger ?? 0;
    const right = params.rightTrigger ?? 0;
    const inRange = (m: number): boolean => m >= 0 && m <= 1;
    if (!(duration >= 0) || !(delay >= 0) || !inRange(strong) || !inRange(weak)
        || !inRange(left) || !inRange(right)) {
      return Promise.reject(new TypeError("a haptic effect's magnitudes are between 0 and 1"));
    }
    const id = ++this.playing;
    const index = this.index;
    return new Promise<GamepadHapticsResult>((resolve) => {
      setTimeout(() => {
        if (id !== this.playing) {
          resolve("preempted");
          return;
        }
        raw.gamepadRumble(index, type === "trigger-rumble", strong, weak, left, right, duration);
        setTimeout(() => resolve(id === this.playing ? "complete" : "preempted"), duration);
      }, delay);
    });
  }

  reset(): Promise<GamepadHapticsResult> {
    this.playing++;
    raw.gamepadRumble(this.index, false, 0, 0, 0, 0, 0);
    if (this.supported.includes("trigger-rumble")) raw.gamepadRumble(this.index, true, 0, 0, 0, 0, 0);
    return Promise.resolve<GamepadHapticsResult>("complete");
  }
}

export class Gamepad {
  readonly index: number;
  readonly id: string;
  readonly mapping: GamepadMappingType = "standard";
  readonly vibrationActuator: GamepadHapticActuator;
  _connected = true;
  _timestamp = 0;
  _axes: number[] = [0, 0, 0, 0];
  _buttons: GamepadButton[] = [];
  _touches: GamepadTouch[] = [];

  constructor(index: number) {
    this.index = index;
    this.id = raw.gamepadId(index);
    this.vibrationActuator = new GamepadHapticActuator(index);
  }

  get connected(): boolean { return this._connected; }
  get timestamp(): number { return this._timestamp; }
  get axes(): number[] { return this._axes; }
  get buttons(): GamepadButton[] { return this._buttons; }
  get touches(): GamepadTouch[] { return this._touches; }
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

const state = new Float64Array(STATE_WORDS);
const pads: (Gamepad | null)[] = [null, null, null, null];

function word(i: number): number {
  return state[i] ?? 0;
}

/// The pads, each brought up to date, at the index each holds. An index no
/// pad holds is `null`; a pad that went is marked disconnected and the index
/// is free for the next one.
export function getGamepads(): (Gamepad | null)[] {
  const slots = raw.gamepadPoll();
  const out: (Gamepad | null)[] = [];
  for (let i = 0; i < slots; i++) {
    const held = pads[i] ?? null;
    if (!raw.gamepadRead(i, state)) {
      if (held !== null) {
        held._connected = false;
        pads[i] = null;
      }
      out.push(null);
      continue;
    }
    const pad = held ?? new Gamepad(i);
    pads[i] = pad;
    update(pad);
    out.push(pad);
  }
  return out;
}

function update(pad: Gamepad): void {
  pad._timestamp = word(1);
  // A new array each time a value changes rather than one written in
  // place: the standard's arrays are frozen, so one a program kept from an
  // earlier question still says what it said then.
  const axes = [word(4), word(5), word(6), word(7)];
  const before = pad._axes;
  if (axes.some((a, k) => a !== before[k])) pad._axes = axes;
  const count = word(2);
  while (pad._buttons.length < count) pad._buttons.push(new GamepadButton());
  for (let b = 0; b < count; b++) {
    const button = pad._buttons[b];
    if (button === undefined) continue;
    const at = 8 + b * 3;
    button._pressed = word(at) !== 0;
    button._touched = word(at + 1) !== 0;
    button._value = word(at + 2);
  }
  const touches: GamepadTouch[] = [];
  const first = 8 + count * 3;
  for (let t = 0; t < word(3); t++) {
    const at = first + t * 4;
    touches.push({
      touchId: word(at),
      surfaceId: word(at + 1),
      position: { x: word(at + 2), y: word(at + 3) },
      surfaceDimensions: null,
    });
  }
  pad._touches = touches;
}
