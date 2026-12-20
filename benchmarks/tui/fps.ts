// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// How many frames a second this can actually draw, which is a different
// question from what a frame costs: the renderer's own time is one term and
// the bytes the terminal has to swallow are the other, and which of them binds
// depends on how much of the screen changed.
//
// Uncapped on purpose. A program that draws on a timer tells you what the timer
// was set to.
import { performance } from "node:perf_hooks";
import {
  Block, Canvas, Color, Constraint, Layout, Rect, Style, Terminal, Tween,
} from "ferrits:tui/widgets";

const argv = process.argv;
const seconds = Number(argv[2] ?? "2");
const mode = argv[3] ?? "partial";

const t = new Terminal().open("off");
const area = t.area;
let frames = 0;
sines = new Array<number>(area.w);
const start = performance.now();
const shades = ["·", "░", "▒", "▓", "█"];
const palette = [
  Style.fore(0x203040),
  Style.fore(0x2f4a6a),
  Style.fore(0x4c7aa8),
  Style.fore(0x7fb3d5),
  Style.fore(0xd6eaf8),
];
let sines: number[] = [];

while ((performance.now() - start) / 1000 < seconds) {
  const phase = frames * 0.06;
  // The column term, which does not change down a row.
  for (let x = 0; x < area.w; x++) sines[x] = Math.sin(x / 6 + phase);
  t.draw((s) => {
    if (mode === "full") {
      // Every cell different from the last frame, which is the worst the
      // diffing renderer can be asked for.
      //
      // The styles are made once and the sine of the column is lifted out of
      // the row loop, because neither is what this is measuring: a per-cell
      // allocation and a per-cell transcendental are the caller's cost and
      // would be hoisted in any real effect too.
      for (let y = 0; y < s.area.h; y++) {
        const cy = Math.cos(y / 4 - phase);
        for (let x = 0; x < s.area.w; x++) {
          const v = sines[x]! + cy;
          const i = v < -0.4 ? 0 : v < 0.2 ? 1 : v < 0.8 ? 2 : v < 1.4 ? 3 : 4;
          s.cell(x, y, shades[i]!, palette[i]!);
        }
      }
      return;
    }
    if (mode === "plasma") {
      // A braille canvas, which is eight dots to the cell: the same field at
      // four times the vertical resolution and a quarter of the cells.
      const c = new Canvas(s.area.w, s.area.h);
      for (let x = 0; x < c.w; x++) {
        const y = (Math.sin(x / 12 + phase) * 0.5 + 0.5) * (c.h - 1);
        c.line(x, y, x, c.h - 1);
      }
      c.render(s, Style.fore(Color.cyan));
      return;
    }
    // One row moving, which is what a list scrolling or a meter ticking is.
    const row = frames % Math.max(1, s.area.h);
    s.rect(0, row, s.area.w, 1, "█", Style.fore(Color.cyan));
    s.text(2, row, ` frame ${frames} `, Style.fore(Color.black).on(Color.cyan));
  });
  frames++;
}

const wall = (performance.now() - start) / 1000;
t.close();
console.error(`mode=${mode} ${area.w}x${area.h} frames=${frames} wall=${wall.toFixed(2)}s fps=${Math.round(frames / wall)}`);
