// The frame loop, and how it shares one thread with promises and timers.
//
// This is the design decision the whole binding turns on, so it is written
// down here rather than left to be inferred from the code.
//
// ## The problem
//
// raylib's own loop is `while (!WindowShouldClose()) { ... }` and it blocks:
// with vsync on, `EndDrawing` sits in the driver until the monitor's next
// vertical blank. This runtime already has an event loop, with `setTimeout`,
// promises, sockets and a thread pool on it, and `ts_run_loop` drives that
// after the top-level body finishes. Two loops, one thread.
//
// Two obvious answers are both wrong:
//
//   * **Block in the swap.** Perfect frame pacing, and every socket waits a
//     whole frame to be read. At 60 Hz that is 16 ms of latency added to
//     everything a program does that is not drawing.
//   * **Pace with `setTimeout`.** Never blocks, and caps the frame rate at a
//     number somebody picked. `setTimeout` clamps to a whole millisecond, so a
//     144 Hz display asking for 6.94 ms gets 7 and loses 1% of its frames;
//     240 Hz asking for 4.17 gets 5 and loses 17%. And it ignores the monitor
//     entirely, which is the thing that decides how fast frames can be.
//
// ## What this does instead
//
// The frame deadline comes from the display. `getMonitorRefreshRate` is the
// monitor's own number, so a 144 Hz screen gets 144 frames and a 60 Hz screen
// gets 60, and `setFps` overrides it for a program that wants otherwise.
//
// Between drawing and that deadline, `frameGap` waits **on the event loop's
// own descriptors** with what is left of the frame as its timeout. A socket that
// becomes readable wakes it the moment the byte lands; a timer due before the
// frame fires on time; and if nothing happens it returns at the deadline, to
// within the nanosecond that `runtime/async.c` sleeps the last millisecond
// for. It is not blocked and it is not paced by a timer.
//
// So the answer to "how fast does this run" is: as fast as the display, with
// the loop fully serviced in between, and `setFps(0)` for as fast as the GPU
// will go.
//
// ## Vsync
//
// `FLAG_VSYNC_HINT` is off here on purpose. With it on the driver blocks
// inside `endDrawing` and this file's pacing has nothing left to do, which is
// the first wrong answer above. What replaces it is the deadline, and the
// tearing vsync exists to prevent is what `setFps` at the refresh rate avoids
// in practice: the frame is presented at the same cadence, it is just not the
// driver that waited. A program that wants the driver to do it can still set
// the flag before `initWindow`, and then this file's wait is simply always
// already past its deadline.

import { getFrameTime, getMonitorRefreshRate, getCurrentMonitor, beginDrawing,
         endDrawing, windowShouldClose, isWindowOpen, frameGap } from "./raw/core";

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

// Read once a loop rather than once a frame. `GetMonitorRefreshRate` asks GLFW
// for the monitor the window is on, and asking it after the window has closed
// -- which the frame that closed it does -- is a warning from GLFW about a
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
/// from GLFW and nothing else.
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
    // Everything the event loop can do, waiting on its own descriptors for
    // what is left of the frame. This is the whole mechanism. It is awaited
    // rather than called because a page cannot wait: there the promise is
    // the next animation frame's, and the frame drawn after it is drawn at
    // the display's own time; on a desktop it is already settled by the
    // time it is answered, and the `await` costs one microtask a frame.
    await frameGap(nextFrame - now);
  }
  queued = [];
  running = null;
  cachedRate = 0;
}
