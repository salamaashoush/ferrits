// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// TerminalTextEffects' `slide`, ported closely enough to be compared against
// `ttfx`'s published number rather than against a simplification of it.
//
// What `ttfx` measured, from `tools/tests/bench_full.py` and its README: a
// 200x50 canvas with `TTFX_BENCH_FILL=1`, which is 46 lines of 190 columns;
// frame pacing off; output to `/dev/null`; best of five; 375 frames for
// `slide`, 76 ms, 4,930 frames a second.
//
// Matched here: the input size, the grouping (row, top to bottom), the default
// `movement_speed` of 0.8 cells a step, the default `gap` of 2 frames between
// groups, `in_out_quad` easing over each path, and the six frames of final
// gradient a character plays once it arrives. Matched most importantly: a
// character that has finished is **out of the active set**, so the work per
// frame falls the way theirs does. A version that redrew every cell every frame
// would be measuring something else and flattering itself.
//
// Not matched, and in this program's favour: their per-character animation is
// scenes and waypoints in a general engine, and this is the one path that
// effect needs. Not matched, and against it: this writes to a real pty with a
// reader draining it, where theirs writes to `/dev/null`.
import { performance } from "node:perf_hooks";
import { Style, Terminal, rgb } from "ferrits:tui/widgets";

const argv = process.argv;
const repeats = Number(argv[2] ?? "5");

// Their canvas geometry, and their input: `LINES - 4` rows of `COLS - 10`.
const t = new Terminal().open("off");
const ROWS = Math.max(1, t.area.h - 4);
const COLS = Math.max(20, t.area.w - 10);
const N = ROWS * COLS;

const SPEED = 0.8;
const GAP = 2;
const GRADIENT_FRAMES = 6;

const filler = "the quick brown fox jumps over the lazy dog";
const chars: string[] = new Array<string>(N);
for (let y = 0; y < ROWS; y++) {
  const line = `benchmark line ${`${y}`.padStart(3, "0")} - ${filler}`;
  const glyphs = [...line];
  for (let x = 0; x < COLS; x++) chars[y * COLS + x] = glyphs[x % glyphs.length]!;
}

// The final gradient, vertical, twelve steps between their three default stops.
const stops = [rgb(0x83, 0x3a, 0xb4), rgb(0xfd, 0x1d, 0x1d), rgb(0xfc, 0xb0, 0x45)];
const gradient: Style[] = [];
for (let i = 0; i < ROWS; i++) {
  const p = ROWS === 1 ? 0 : i / (ROWS - 1);
  const seg = p < 0.5 ? 0 : 1;
  const local = p < 0.5 ? p * 2 : (p - 0.5) * 2;
  const a = stops[seg]!;
  const b = stops[seg + 1]!;
  const ar = Math.floor(a / 65536) % 256, ag = Math.floor(a / 256) % 256, ab = a % 256;
  const br = Math.floor(b / 65536) % 256, bg = Math.floor(b / 256) % 256, bb = b % 256;
  // Quantised to twelve steps, which is their `final_gradient_steps` default.
  const q = Math.round(local * 11) / 11;
  gradient.push(
    Style.fore(
      Math.round(ar + (br - ar) * q) * 65536 +
        Math.round(ag + (bg - ag) * q) * 256 +
        Math.round(ab + (bb - ab) * q),
    ),
  );
}
const plain = Style.fore(rgb(0xc8, 0xc8, 0xc8));

// One entry per character: where it starts, where it ends, how many steps that
// takes at the movement speed, and which frame it is allowed to set off on.
const startX = new Int32Array(N);
const endX = new Int32Array(N);
const steps = new Int32Array(N);
const begin = new Int32Array(N);
// The active set, as indices. A character leaves it when its gradient is done,
// which is what makes the later frames cheap.
let active = new Int32Array(N);
let activeCount = 0;

function reset(): void {
  activeCount = 0;
  for (let y = 0; y < ROWS; y++) {
    for (let x = 0; x < COLS; x++) {
      const i = y * COLS + x;
      // The default is no merge and no reversal: every group is reversed and
      // sets off from one column left of the canvas.
      startX[i] = -1;
      endX[i] = x;
      steps[i] = Math.max(1, Math.ceil((x + 1) / SPEED));
      begin[i] = y * GAP;
      active[activeCount] = i;
      activeCount++;
    }
  }
}

function easeInOutQuad(p: number): number {
  return p < 0.5 ? 2 * p * p : 1 - 2 * (1 - p) * (1 - p);
}

const drawnX = new Int32Array(N);
const next = new Int32Array(N);

/// One whole animation, to completion. Answers how many frames it took.
function run(): number {
  reset();
  for (let i = 0; i < N; i++) drawnX[i] = -9999;
  let frame = 0;
  while (activeCount > 0) {
    t.draw((s) => {
      let kept = 0;
      for (let k = 0; k < activeCount; k++) {
        const i = active[k]!;
        const step = frame - begin[i]!;
        if (step < 0) {
          next[kept] = i;
          kept++;
          continue;
        }
        const n = steps[i]!;
        if (step > n + GRADIENT_FRAMES) continue;
        const arrived = step >= n;
        const at = arrived
          ? endX[i]!
          : Math.round(
              startX[i]! + (endX[i]! - startX[i]!) * easeInOutQuad(step / n),
            );
        // A character that arrived plays its gradient and then leaves; one
        // still moving stays. Either way it is only written where it is.
        const style = arrived ? gradient[Math.floor(i / COLS)]! : plain;
        if (at >= 0 && at < s.area.w) s.cell(at, Math.floor(i / COLS), chars[i]!, style);
        drawnX[i] = at;
        if (step <= n + GRADIENT_FRAMES) {
          next[kept] = i;
          kept++;
        }
      }
      for (let k = 0; k < kept; k++) active[k] = next[k]!;
      activeCount = kept;
    });
    frame++;
    if (frame > 5000) break;
  }
  return frame;
}

// Best of `repeats`, which is what their harness reports.
let frames = 0;
let best = 1e9;
for (let r = 0; r < repeats; r++) {
  const t0 = performance.now();
  frames = run();
  const ms = performance.now() - t0;
  if (ms < best) best = ms;
}

t.close();
console.error(
  `slide ${COLS}x${ROWS} cells=${N} frames=${frames} best=${best.toFixed(1)}ms ` +
    `fps=${Math.round(frames / (best / 1000))} (best of ${repeats})`,
);
