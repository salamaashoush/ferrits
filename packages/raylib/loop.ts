// Renderer callbacks and begin/end drawing remain here. Waiting uses the same
// frame provider as Window.nextFrame, leaving the event loop free between frames.
// Native refresh-rate deadlines do not synchronize to vblank or prevent tearing;
// opting into raylib's vsync can still block inside the driver's buffer swap.

import { getFrameTime, getMonitorRefreshRate, getCurrentMonitor, beginDrawing,
         endDrawing, windowShouldClose, isWindowOpen } from "./raw/core";
import { frameGap } from "ferrits:loop";

/// What a frame callback is handed: seconds since the last one, which is the
/// number every piece of game logic is written against.
export type FrameFn = (dt: number) => void;

// The frame deadline, in the same milliseconds `performance.now` counts.
let nextFrame = 0;
// Milliseconds a frame is allowed to take.
//
// Three states, not two. `-1` is "nothing has asked", which means the monitor's
// own refresh rate and is the default; `0` is uncapped, which is what
// `setFps(0)` means and what a benchmark wants; anything else is the interval.
// It was two states first, and `setFps(0)` then quietly meant the display rate
// while the documentation said it meant uncapped.
let budget = -1;
let queued: FrameFn[] = [];
// The promise every caller of `frame` or `frameLoop` is waiting on. One, not
// one each: they are all waiting for the same loop to end, and handing back a
// second promise that resolved immediately was a `await frame(...)` that
// returned before the first frame had been drawn.
let running: Promise<void> | null = null;

/// Frames per second. `0` is uncapped, which is what a benchmark wants; leave
/// it alone for the monitor's own refresh rate, which is what a game wants.
///
/// Not `setTargetFPS`, which is raylib's and makes `endDrawing` sleep: that
/// sleep is inside the driver where the event loop cannot be pumped.
export function setFps(fps: number): void {
  budget = fps > 0 ? 1000 / fps : 0;
}

/// Back to the monitor's rate, whatever `setFps` said.
export function setDisplayFps(): void {
  budget = -1;
}

/// The rate frames are being paced at: the monitor's unless `setFps` said
/// otherwise, and `0` where it said uncapped.
export function fps(): number {
  if (budget === 0) return 0;
  return budget > 0 ? 1000 / budget : displayRate();
}

// Read once a loop rather than once a frame. `GetMonitorRefreshRate` asks SDL
// for the monitor the window is on, and asking it after the window has closed
// -- which the frame that closed it does -- is a warning from SDL about a
// library that is no longer initialised.
let cachedRate = 0;

function displayRate(): number {
  if (cachedRate === 0 && isWindowOpen()) {
    const hz = getMonitorRefreshRate(getCurrentMonitor());
    cachedRate = hz > 0 ? hz : 60;
  }
  return cachedRate === 0 ? 60 : cachedRate;
}

function displayBudget(): number {
  if (budget === 0) return 0;
  return budget > 0 ? budget : 1000 / displayRate();
}

/// One frame, exactly as a browser's `requestAnimationFrame` schedules one:
/// the callback runs once, before the next present, and re-registering from
/// inside it is how a loop is written.
///
///     function tick(dt: number) {
///       draw.begin();
///       draw.clear(RAYWHITE);
///       draw.text(`${Math.round(1 / dt)} fps`, new Vector2(10, 10));
///       draw.end();
///       requestAnimationFrame(tick);
///     }
///     requestAnimationFrame(tick);
///
/// Unlike the browser's, this one does not wrap the drawing for you: raylib's
/// `beginDrawing` and `endDrawing` are yours, because a frame that renders to
/// a texture first has more than one pair of them. `frame` below does wrap it.
export function requestAnimationFrame(cb: FrameFn): void {
  queued.push(cb);
  void drive();
}

/// The loop, for a program that would rather write one than register a
/// callback. Resolves when the window closes.
export function frameLoop(draw: FrameFn): Promise<void> {
  const again = (dt: number): void => {
    draw(dt);
    if (isWindowOpen() && !windowShouldClose()) requestAnimationFrame(again);
  };
  queued.push(again);
  return drive();
}

/// The loop most programs want: `beginDrawing`, your callback, `endDrawing`,
/// once per frame until the window closes, at the rate the display runs.
///
///     window.open(900, 560, "hello");
///     await frame((dt) => {
///       draw.clear(RAYWHITE);
///       draw.circle(mouse.position, 24, RED);
///     });
///
/// The pair is wrapped so an early `return` in the middle of a frame cannot
/// leave the batch open, and it is skipped altogether on the frame a callback
/// closes the window in: `endDrawing` on a window that is gone is a warning
/// from the platform and nothing else.
export function frame(draw: FrameFn): Promise<void> {
  return frameLoop((dt) => {
    if (!isWindowOpen()) return;
    beginDrawing();
    draw(dt);
    if (isWindowOpen()) endDrawing();
  });
}

function drive(): Promise<void> {
  if (running === null) running = run();
  return running;
}

// One `await` before the first frame, so that a caller registering a callback
// at the top level gets the rest of its own body run first. That is what
// `requestAnimationFrame` does everywhere else, and without it a program that
// registers and then opens its window would draw before there was one.
async function run(): Promise<void> {
  await Promise.resolve();
  nextFrame = performance.now();
  while (queued.length > 0 && isWindowOpen()) {
    const due = queued;
    queued = [];
    const dt = getFrameTime();
    for (const cb of due) cb(dt);
    // The deadline moves by exactly one budget rather than being set from the
    // clock, so a frame that ran long is made up by the next one instead of
    // the whole loop drifting. A frame more than a budget late resets it,
    // because catching up on a hundred missed frames after a window drag is a
    // burst nobody wants to watch.
    nextFrame += displayBudget();
    const now = performance.now();
    if (nextFrame < now) nextFrame = now;
    // Both targets defer through the shared frame provider. The browser chooses
    // its animation-frame cadence; native waits retain this fractional deadline.
    await frameGap(nextFrame - now);
  }
  queued = [];
  running = null;
  cachedRate = 0;
}
