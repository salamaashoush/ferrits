// TerminalTextEffects' `slide`, paced so it can be watched rather than
// measured. `benchmarks/tui/effects.ts` is the same effect uncapped, which is
// where the frame rate comes from.
//
// Reads its text from standard input where there is any, and falls back to
// something to look at where there is not.
//
//   ferrits run examples/tui/slide.ts
//   cat README.md | ferrits run examples/tui/slide.ts
import { performance } from "node:perf_hooks";
import { Color, Style, Terminal, rgb } from "ferrits:tui/widgets";
import { readFileSync } from "node:fs";

const FPS = Number(process.argv[2] ?? "60");
const SPEED = 0.8;
const GAP = 2;

let text = "";
try {
  // A pipe has something to read; a terminal has not, and reading it would
  // block on the keys this program is about to wait for.
  if (!process.stdin.isTTY) text = readFileSync("/dev/stdin", "utf8");
} catch {
  text = "";
}
if (text.trim() === "") {
  text = [
    "",
    "   ferrits",
    "",
    "   a typed subset of TypeScript, compiled",
    "   through LLVM with reference counting",
    "   and no garbage collector at all",
    "",
    "   this is ferrits:tui drawing 8,740 cells",
    "   at ten thousand frames a second",
    "",
    "   press q to leave",
    "",
  ].join("\n");
}

const t = new Terminal().open("off");
const lines = text.split("\n");
const H = Math.min(lines.length, t.area.h);
const W = t.area.w;

const stops = [rgb(0x83, 0x3a, 0xb4), rgb(0xfd, 0x1d, 0x1d), rgb(0xfc, 0xb0, 0x45)];
const gradient: Style[] = [];
for (let y = 0; y < H; y++) {
  const p = H === 1 ? 0 : y / (H - 1);
  const seg = p < 0.5 ? 0 : 1;
  const q = Math.round((p < 0.5 ? p * 2 : (p - 0.5) * 2) * 11) / 11;
  const a = stops[seg]!;
  const b = stops[seg + 1]!;
  const ar = Math.floor(a / 65536) % 256, ag = Math.floor(a / 256) % 256, ab = a % 256;
  const br = Math.floor(b / 65536) % 256, bg = Math.floor(b / 256) % 256, bb = b % 256;
  gradient.push(Style.fore(
    Math.round(ar + (br - ar) * q) * 65536 +
    Math.round(ag + (bg - ag) * q) * 256 +
    Math.round(ab + (bb - ab) * q),
  ));
}
const plain = Style.fore(Color.grey);

function easeInOutQuad(p: number): number {
  return p < 0.5 ? 2 * p * p : 1 - 2 * (1 - p) * (1 - p);
}

let frame = 0;
let running = true;
let last = performance.now();
const period = 1000 / Math.max(1, FPS);

while (running) {
  t.draw((s) => {
    for (let y = 0; y < H; y++) {
      const glyphs = [...(lines[y] ?? "")];
      const begin = y * GAP;
      const step = frame - begin;
      if (step < 0) continue;
      for (let x = 0; x < glyphs.length && x < W; x++) {
        const ch = glyphs[x]!;
        if (ch === " ") continue;
        const n = Math.max(1, Math.ceil((x + 1) / SPEED));
        const arrived = step >= n;
        const at = arrived
          ? x
          : Math.round(-1 + (x + 1) * easeInOutQuad(step / n));
        if (at >= 0 && at < W) s.cell(at, y, ch, arrived ? gradient[y]! : plain);
      }
    }
  });
  frame++;

  // Restart once everything has arrived and been looked at for a moment.
  if (frame > H * GAP + Math.ceil(W / SPEED) + FPS * 2) frame = 0;

  const wait = Math.max(1, Math.round(period - (performance.now() - last)));
  last = performance.now();
  const e = t.waitFor(wait);
  if (e !== undefined && e.isKey) {
    const b = e.binding;
    if (b === "q" || b === "escape" || b === "ctrl-c") running = false;
    else if (b === "space") frame = 0;
  }
}
t.close();
