// Keyboard, mouse, gamepad and touch, as questions rather than as calls.
//
// raylib asks `IsKeyDown`, `IsKeyPressed`, `IsKeyReleased`, `IsKeyUp` and four
// more for every device. Here there is one object per device with the four
// questions on it, so `input.down(Key.Space)` and `mouse.pressed(Mouse.Left)`
// read the same way and there is nothing to remember about which noun goes
// where.

import * as raw from "./raw/core";
import { Vector2 } from "@ferrits/math/linear";

class Keyboard {
  /// Held right now. What movement is written against.
  down(key: number): boolean { return raw.isKeyDown(key); }
  /// Went down this frame. What a jump is written against.
  pressed(key: number): boolean { return raw.isKeyPressed(key); }
  /// Went down this frame or repeated because it is being held, which is what
  /// a text cursor and a menu want and what `pressed` deliberately is not.
  repeated(key: number): boolean { return raw.isKeyPressedRepeat(key); }
  released(key: number): boolean { return raw.isKeyReleased(key); }
  up(key: number): boolean { return raw.isKeyUp(key); }

  /// Any of them, which is what "press any key to start" needs.
  anyPressed(keys: number[]): boolean {
    for (const k of keys) if (raw.isKeyPressed(k)) return true;
    return false;
  }
  anyDown(keys: number[]): boolean {
    for (const k of keys) if (raw.isKeyDown(k)) return true;
    return false;
  }

  /// `-1`, `0` or `1` from a pair of keys, which is what almost every movement
  /// in a 2D game actually wants: `input.axis(Key.A, Key.D)`.
  axis(negative: number, positive: number): number {
    return (raw.isKeyDown(positive) ? 1 : 0) - (raw.isKeyDown(negative) ? 1 : 0);
  }

  /// A direction from four keys, already normalised, so moving diagonally is
  /// not faster than moving straight.
  direction(left: number, right: number, up: number, down: number): Vector2 {
    const v = new Vector2(this.axis(left, right), this.axis(up, down));
    return v.lengthSqr > 0 ? v.normalize() : v;
  }

  /// The characters typed this frame, which is not the same question as which
  /// keys went down: a key gives `Key.A` and this gives `"A"` or `"a"`
  /// depending on shift, and gives `"é"` for a dead-key sequence that took
  /// three keystrokes.
  get typed(): string {
    let out = "";
    for (;;) {
      const c = raw.getCharPressed();
      if (c === 0) return out;
      out += String.fromCodePoint(c);
    }
  }

  /// Whether Escape closes the window, which raylib does by default and a game
  /// with a pause menu does not want.
  set exitKey(key: number) { raw.setExitKey(key); }
}

class Mouse {
  get position(): Vector2 { return raw.getMousePosition(); }
  set position(v: Vector2) { raw.setMousePosition(Math.round(v.x), Math.round(v.y)); }
  get x(): number { return raw.getMouseX(); }
  get y(): number { return raw.getMouseY(); }
  /// How far it moved this frame, which is what a camera drag integrates.
  get delta(): Vector2 { return raw.getMouseDelta(); }
  /// The wheel, as one number: positive is away from you. `wheelV` is the same
  /// reading for a trackpad, which scrolls in two directions at once.
  get wheel(): number { return raw.getMouseWheelMove(); }
  get wheelV(): Vector2 { return raw.getMouseWheelMoveV(); }

  down(button: number): boolean { return raw.isMouseButtonDown(button); }
  pressed(button: number): boolean { return raw.isMouseButtonPressed(button); }
  released(button: number): boolean { return raw.isMouseButtonReleased(button); }
  up(button: number): boolean { return raw.isMouseButtonUp(button); }

  set cursor(shape: number) { raw.setMouseCursor(shape); }
  show(): void { raw.showCursor(); }
  hide(): void { raw.hideCursor(); }
  get hidden(): boolean { return raw.isCursorHidden(); }
  /// Locked to the window and invisible, which is what a first-person camera
  /// wants: `delta` keeps reporting movement with nowhere for the pointer to go.
  lock(): void { raw.disableCursor(); }
  unlock(): void { raw.enableCursor(); }
  get onScreen(): boolean { return raw.isCursorOnScreen(); }

  setOffset(v: Vector2): void { raw.setMouseOffset(v.x, v.y); }
  setScale(v: Vector2): void { raw.setMouseScale(v.x, v.y); }
}

class Gamepad {
  readonly index: number;
  constructor(index: number) { this.index = index; }

  get connected(): boolean { return raw.isGamepadAvailable(this.index); }
  get name(): string { return raw.getGamepadName(this.index); }

  down(button: number): boolean { return raw.isGamepadButtonDown(this.index, button); }
  pressed(button: number): boolean { return raw.isGamepadButtonPressed(this.index, button); }
  released(button: number): boolean { return raw.isGamepadButtonReleased(this.index, button); }
  up(button: number): boolean { return raw.isGamepadButtonUp(this.index, button); }

  /// One stick axis, in `[-1, 1]`.
  axis(axis: number): number { return raw.getGamepadAxisMovement(this.index, axis); }

  /// A stick as a vector, with a dead zone taken out: a controller at rest
  /// reports a small non-zero reading, and a game that trusts it drifts.
  stick(xAxis: number, yAxis: number, deadZone = 0.15): Vector2 {
    const v = new Vector2(this.axis(xAxis), this.axis(yAxis));
    const n = v.length;
    if (n < deadZone) return new Vector2(0, 0);
    // Rescaled from the edge of the dead zone rather than clipped, so the
    // first movement past it is small instead of a jump to `deadZone`.
    return v.scale(((n - deadZone) / (1 - deadZone)) / n);
  }

  rumble(left: number, right: number, seconds: number): void {
    raw.setGamepadVibration(this.index, left, right, seconds);
  }
}

class Touch {
  get count(): number { return raw.getTouchPointCount(); }
  position(index = 0): Vector2 { return raw.getTouchPosition(index); }
  /// Which finger this is, so a two-finger gesture can tell them apart across
  /// frames.
  id(index: number): number { return raw.getTouchPointId(index); }
  /// The gesture recogniser raylib runs over the touch points: pinch, swipe,
  /// tap, hold. `Gesture` in `ferrits:raylib/raylib` has the values.
  get gesture(): number { return raw.getGestureDetected(); }
  get pinch(): Vector2 { return raw.getGesturePinchVector(); }
  get pinchAngle(): number { return raw.getGesturePinchAngle(); }
  get dragAngle(): number { return raw.getGestureDragAngle(); }
  get drag(): Vector2 { return raw.getGestureDragVector(); }
  get holdDuration(): number { return raw.getGestureHoldDuration(); }
  enable(flags: number): void { raw.setGesturesEnabled(flags); }
}

export const input = new Keyboard();
export const mouse = new Mouse();
export const touch = new Touch();

/// The four raylib tracks. `pad()` with no argument is the first one, which is
/// the only one a single-player game ever asks for.
const pads = [new Gamepad(0), new Gamepad(1), new Gamepad(2), new Gamepad(3)];
export function pad(index = 0): Gamepad {
  return pads[index] ?? pads[0]!;
}

export { Gamepad, Keyboard, Mouse, Touch };
