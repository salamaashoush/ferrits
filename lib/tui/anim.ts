// Movement between frames.
//
// A terminal program draws when something changed, and a value that changes in
// one step arrives in one step: a gauge jumps, a bar snaps, a selection
// teleports. What makes an interface feel continuous is drawing on a cadence
// and moving the values a fraction of the way each time, and none of that is
// something the renderer can do for you, because only the program knows what
// the value means.
//
// Everything here is a function of **elapsed time** and not of frame count. A
// spinner advanced one frame at a time turns at whatever rate the loop happens
// to run at, which is a different speed on a busy machine and a different speed
// again over a slow link. These take the seconds since the last frame.

/// The frame clock: how long the last frame took, and how fast they are going.
export class Clock {
  #last: number;
  #start: number;
  #frames: number;
  #fpsAt: number;
  #fpsFrames: number;
  #fps: number;

  constructor(now: number) {
    this.#last = now;
    this.#start = now;
    this.#frames = 0;
    this.#fpsAt = now;
    this.#fpsFrames = 0;
    this.#fps = 0;
  }

  /// Seconds since the last tick. Clamped, because a program that was
  /// suspended, or that stopped at a breakpoint, comes back with a delta of
  /// minutes and every tween in it would snap to its target at once.
  tick(now: number): number {
    const dt = Math.max(0, Math.min(0.25, (now - this.#last) / 1000));
    this.#last = now;
    this.#frames++;
    this.#fpsFrames++;
    if (now - this.#fpsAt >= 500) {
      this.#fps = (this.#fpsFrames * 1000) / (now - this.#fpsAt);
      this.#fpsAt = now;
      this.#fpsFrames = 0;
    }
    return dt;
  }

  get elapsed(): number {
    return (this.#last - this.#start) / 1000;
  }
  get frames(): number {
    return this.#frames;
  }
  get fps(): number {
    return this.#fps;
  }
}

/// A number that moves toward a target rather than jumping to it.
///
/// Exponential smoothing rather than a fixed step per frame, for the reason
/// everything here is about time: `v += (target - v) * (1 - exp(-dt / tau))` is
/// the same curve at any frame rate, never overshoots, and needs no state but
/// the value. `tau` is the time constant, roughly the seconds it takes to close
/// two thirds of the distance.
export class Tween {
  value: number;
  target: number;
  tau: number;

  constructor(value: number, tau: number) {
    this.value = value;
    this.target = value;
    this.tau = tau <= 0 ? 0.001 : tau;
  }

  /// Where it should end up. The journey is `tick`'s business.
  to(target: number): Tween {
    this.target = target;
    return this;
  }

  /// There immediately, for a value that should not animate this once: a
  /// resize, or the first frame, where easing in from zero is not a transition
  /// but a program that looks broken while it starts.
  jump(target: number): Tween {
    this.target = target;
    this.value = target;
    return this;
  }

  tick(dt: number): number {
    this.value += (this.target - this.value) * (1 - Math.exp(-dt / this.tau));
    return this.value;
  }

  /// Near enough that another frame would not show a difference. What a loop
  /// that only redraws when something moved asks.
  settled(epsilon: number): boolean {
    return Math.abs(this.target - this.value) <= epsilon;
  }
}

/// A row of tweens, for a value there are several of: one per core, one per
/// bar. The list grows to whatever it is handed, so a machine whose core count
/// changes under it does not need the caller to notice.
export class Tweens {
  #items: Tween[];
  #tau: number;

  constructor(tau: number) {
    this.#items = [];
    this.#tau = tau;
  }

  to(targets: number[]): Tweens {
    while (this.#items.length < targets.length) {
      // A new one starts where it is going, not at zero: a core that appears
      // mid-run should not sweep up from the bottom as if it had been idle.
      this.#items.push(new Tween(targets[this.#items.length]!, this.#tau));
    }
    for (let i = 0; i < targets.length; i++) this.#items[i]!.to(targets[i]!);
    return this;
  }

  tick(dt: number): number[] {
    const out: number[] = [];
    for (const t of this.#items) out.push(t.tick(dt));
    return out;
  }

  get values(): number[] {
    return this.#items.map((t) => t.value);
  }
}

/// Nought to one and back, on a period. What a blinking cursor, a breathing
/// border or an attention flash is.
///
/// Not the terminal's own blink attribute, which half of them ignore, the other
/// half render at a rate nobody chose, and which cannot be eased.
export class Pulse {
  #at: number;
  #period: number;

  constructor(period: number) {
    this.#at = 0;
    this.#period = period <= 0 ? 1 : period;
  }

  tick(dt: number): number {
    this.#at = (this.#at + dt / this.#period) % 1;
    return this.value;
  }

  /// A triangle rather than a sine, because a sine spends most of its time near
  /// the ends and a pulse that is meant to be noticed should not.
  get value(): number {
    return this.#at < 0.5 ? this.#at * 2 : 2 - this.#at * 2;
  }

  /// Whether this half of the cycle is the on one, for something that blinks
  /// rather than fades.
  get on(): boolean {
    return this.#at < 0.5;
  }
}

/// Shapes for a value already between nought and one. What `Tween` does is a
/// curve of its own; these are for a progress that a program is driving itself.
export function easeOut(t: number): number {
  const x = Math.max(0, Math.min(1, t));
  return 1 - (1 - x) * (1 - x);
}

export function easeIn(t: number): number {
  const x = Math.max(0, Math.min(1, t));
  return x * x;
}

export function easeInOut(t: number): number {
  const x = Math.max(0, Math.min(1, t));
  return x < 0.5 ? 2 * x * x : 1 - 2 * (1 - x) * (1 - x);
}

/// Between two numbers, and between two colours.
export function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * Math.max(0, Math.min(1, t));
}

/// The same across a 24-bit colour, one channel at a time. Mixing the packed
/// integers instead would run red into green at every carry.
export function mix(a: number, b: number, t: number): number {
  const f = Math.max(0, Math.min(1, t));
  const ar = Math.floor(a / 65536) % 256;
  const ag = Math.floor(a / 256) % 256;
  const ab = a % 256;
  const br = Math.floor(b / 65536) % 256;
  const bg = Math.floor(b / 256) % 256;
  const bb = b % 256;
  return (
    Math.round(ar + (br - ar) * f) * 65536 +
    Math.round(ag + (bg - ag) * f) * 256 +
    Math.round(ab + (bb - ab) * f)
  );
}
