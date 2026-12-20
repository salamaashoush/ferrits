// Tetris on a native window, drawn with WebGPU.
//
// Every rectangle on the screen is one instance of the same two-triangle
// quad: the well, the settled stack, the falling piece, its ghost, the next
// queue, the hold box and the digits of the score. One storage buffer of
// `{rect, colour}` is written a frame and one `draw(6, count)` puts it up,
// which is the shape a two-dimensional renderer wants and is why there is no
// texture and no depth buffer here.
//
//     ferrits run --release examples/webgpu/tetris.ts
//
// Arrow keys move and soft-drop, `Up` or `X` turns clockwise and `Z` widdershins,
// `Space` is a hard drop, `C` holds, `P` pauses, `Escape` or `q` quits.
//
// `FERRITS_FRAMES` is how many frames to run before it closes, `FERRITS_SEED`
// fixes the bag order so the same seed plays the same game, and
// `FERRITS_LEVEL` starts it above the first, which is the speed rather than
// the scoring: every version of this game offers it. `FERRITS_TETRIS_DEMO=1`
// plays it, which is the attract mode and what a run with nobody at the
// keyboard needs to clear a line.

import { Window } from "ferrits:window";
import { gpu, GPUBufferUsage, type GPUTextureFormat } from "ferrits:webgpu";

const FRAMES = Number(process.env["FERRITS_FRAMES"] ?? "100000");
const SEED = Number(process.env["FERRITS_SEED"] ?? "20260921");
const START = Math.max(1, Number(process.env["FERRITS_LEVEL"] ?? "1"));
// An attract mode, which is also the only way a run with nobody at the
// keyboard clears a line.
const DEMO = process.env["FERRITS_TETRIS_DEMO"] === "1";

const COLUMNS = 10;
const ROWS = 20;
// Two rows above the well, where a piece spawns and which are not drawn. A
// piece that cannot spawn inside them is the game over.
const HIDDEN = 2;
const CELL = 30;
const MARGIN = 24;
const PANEL = 7 * CELL;
const WIDTH = MARGIN * 3 + COLUMNS * CELL + PANEL;
const HEIGHT = MARGIN * 2 + ROWS * CELL;

// Each rotation as sixteen bits over a four-by-four box, the top-left corner
// first. A table beats a rotation routine here: the kicks a rotation needs
// are the table's own business, and these are the shapes every Tetris has.
const SHAPES: readonly (readonly number[])[] = [
  [0x0f00, 0x2222, 0x00f0, 0x4444], // I
  [0x8e00, 0x6440, 0x0e20, 0x44c0], // J
  [0x2e00, 0x4460, 0x0e80, 0xc440], // L
  [0x6600, 0x6600, 0x6600, 0x6600], // O
  [0x6c00, 0x4620, 0x06c0, 0x8c40], // S
  [0x4e00, 0x4640, 0x0e40, 0x4c40], // T
  [0xc600, 0x2640, 0x0c60, 0x4c80], // Z
];

const COLOURS: readonly (readonly number[])[] = [
  [0.09, 0.10, 0.16, 1], // an empty cell, which is the well's own colour
  [0.36, 0.80, 0.88, 1], // I
  [0.29, 0.44, 0.86, 1], // J
  [0.91, 0.58, 0.27, 1], // L
  [0.93, 0.83, 0.33, 1], // O
  [0.45, 0.80, 0.42, 1], // S
  [0.68, 0.43, 0.87, 1], // T
  [0.89, 0.36, 0.42, 1], // Z
];

// What a line is worth at level one, by how many went at once. The level
// multiplies it, which is the rule every version of this game has kept.
const LINE_SCORE = [0, 40, 100, 300, 1200];

const SHADER = `
struct Screen { size: vec2f, origin: vec2f, scale: vec2f, pad: vec2f }
struct Quad { rect: vec4f, colour: vec4f }

@group(0) @binding(0) var<uniform> screen: Screen;
@group(0) @binding(1) var<storage, read> quads: array<Quad>;

struct Vertex {
  @builtin(position) position: vec4f,
  @location(0) colour: vec4f,
}

@vertex fn vertex(@builtin(vertex_index) vertex: u32,
    @builtin(instance_index) instance: u32) -> Vertex {
  let corners = array(vec2f(0, 0), vec2f(1, 0), vec2f(0, 1),
                      vec2f(0, 1), vec2f(1, 0), vec2f(1, 1));
  let quad = quads[instance];
  // The layout below is written at one size and the window is whatever the
  // compositor gave it, so the board is scaled to fit and centred in what is
  // left over.
  let point = screen.origin + (quad.rect.xy + corners[vertex] * quad.rect.zw) * screen.scale;
  var out: Vertex;
  // Pixels with the origin at the top left, which is what the layout below
  // is written in, into clip space.
  out.position = vec4f(point.x / screen.size.x * 2.0 - 1.0,
                       1.0 - point.y / screen.size.y * 2.0, 0.0, 1.0);
  out.colour = quad.colour;
  return out;
}

@fragment fn fragment(@location(0) colour: vec4f) -> @location(0) vec4f {
  return colour;
}
`;

// A seeded generator, so a seed plays one game rather than a different one
// every run. `Math.random` would make the gate's run unrepeatable.
function mulberry(seed: number): () => number {
  let state = seed >>> 0;
  return () => {
    state = (state + 0x6d2b79f5) >>> 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const random = mulberry(SEED);

// Seven pieces shuffled and dealt, then seven more: the bag is what stops a
// run of four S pieces, and every modern Tetris deals this way.
let bag: number[] = [];
function nextPiece(): number {
  if (bag.length === 0) {
    bag = [0, 1, 2, 3, 4, 5, 6];
    for (let i = bag.length - 1; i > 0; i--) {
      const j = Math.floor(random() * (i + 1));
      const swap = bag[i]!;
      bag[i] = bag[j]!;
      bag[j] = swap;
    }
  }
  return bag.pop()!;
}

const board = new Int32Array(COLUMNS * (ROWS + HIDDEN));

let piece = nextPiece();
let rotation = 0;
let pieceX = 3;
let pieceY = 0;
let queue = [nextPiece(), nextPiece(), nextPiece()];
let held = -1;
let heldThisPiece = false;
let score = 0;
let lines = 0;
let level = START;
let over = false;
let paused = false;

function cellsOf(kind: number, turn: number): number[] {
  const mask = SHAPES[kind]![turn & 3]!;
  const out: number[] = [];
  for (let bit = 0; bit < 16; bit++) {
    if ((mask & (0x8000 >> bit)) !== 0) out.push(bit);
  }
  return out;
}

function fits(kind: number, turn: number, atX: number, atY: number): boolean {
  for (const bit of cellsOf(kind, turn)) {
    const x = atX + (bit & 3);
    const y = atY + (bit >> 2);
    if (x < 0 || x >= COLUMNS || y >= ROWS + HIDDEN) return false;
    if (y >= 0 && board[y * COLUMNS + x]! !== 0) return false;
  }
  return true;
}

/// A turn, with the two sideways nudges a wall or a neighbour needs. This is
/// not the whole of the Super Rotation System's kick table, which is fifteen
/// more rows for what a player feels as one thing: a piece against a wall
/// turns anyway.
function rotate(direction: number): void {
  const turn = (rotation + direction + 4) & 3;
  for (const kick of [0, -1, 1, -2, 2]) {
    if (fits(piece, turn, pieceX + kick, pieceY)) {
      rotation = turn;
      pieceX += kick;
      return;
    }
  }
}

function settle(): void {
  for (const bit of cellsOf(piece, rotation)) {
    const x = pieceX + (bit & 3);
    const y = pieceY + (bit >> 2);
    if (y >= 0) board[y * COLUMNS + x] = piece + 1;
  }
  let cleared = 0;
  for (let y = ROWS + HIDDEN - 1; y >= 0; y--) {
    let full = true;
    for (let x = 0; x < COLUMNS; x++) {
      if (board[y * COLUMNS + x]! === 0) full = false;
    }
    if (!full) continue;
    cleared++;
    // Everything above falls by one, and the row is read again because what
    // fell into it may be full as well.
    for (let above = y; above > 0; above--) {
      for (let x = 0; x < COLUMNS; x++) {
        board[above * COLUMNS + x] = board[(above - 1) * COLUMNS + x]!;
      }
    }
    for (let x = 0; x < COLUMNS; x++) board[x] = 0;
    y++;
  }
  if (cleared > 0) {
    score += LINE_SCORE[cleared]! * level;
    lines += cleared;
    level = START + Math.floor(lines / 10);
  }
  spawn();
}

function spawn(): void {
  piece = queue.shift()!;
  queue.push(nextPiece());
  rotation = 0;
  pieceX = 3;
  pieceY = 0;
  heldThisPiece = false;
  if (!fits(piece, rotation, pieceX, pieceY)) over = true;
}

function hold(): void {
  if (heldThisPiece) return;
  const swap = held;
  held = piece;
  if (swap < 0) {
    piece = queue.shift()!;
    queue.push(nextPiece());
  } else {
    piece = swap;
  }
  rotation = 0;
  pieceX = 3;
  pieceY = 0;
  heldThisPiece = true;
  if (!fits(piece, rotation, pieceX, pieceY)) over = true;
}

function drop(): void {
  if (fits(piece, rotation, pieceX, pieceY + 1)) pieceY++;
  else settle();
}

function landing(): number {
  let y = pieceY;
  while (fits(piece, rotation, pieceX, y + 1)) y++;
  return y;
}

/// Where to put the piece, weighed the way every Tetris heuristic does it:
/// a flat, low stack with no roofed-over holes beats a tall ragged one, and
/// a line cleared now is worth more than the shape it leaves.
///
/// Every column and every turn is tried against a copy of the well, which is
/// forty placements a piece and nothing a frame.
function plan(): { x: number; turn: number } {
  let bestX = pieceX;
  let bestTurn = rotation;
  let best = -Infinity;
  const trial = new Int32Array(board.length);
  for (let turn = 0; turn < 4; turn++) {
    for (let x = -2; x < COLUMNS; x++) {
      if (!fits(piece, turn, x, 0)) continue;
      let y = 0;
      while (fits(piece, turn, x, y + 1)) y++;
      trial.set(board);
      for (const bit of cellsOf(piece, turn)) {
        const cx = x + (bit & 3);
        const cy = y + (bit >> 2);
        if (cy >= 0) trial[cy * COLUMNS + cx] = piece + 1;
      }
      let cleared = 0;
      let holes = 0;
      let height = 0;
      let bumps = 0;
      let previous = -1;
      for (let row = 0; row < ROWS + HIDDEN; row++) {
        let full = true;
        for (let column = 0; column < COLUMNS; column++) {
          if (trial[row * COLUMNS + column]! === 0) full = false;
        }
        if (full) cleared++;
      }
      for (let column = 0; column < COLUMNS; column++) {
        let top = ROWS + HIDDEN;
        for (let row = 0; row < ROWS + HIDDEN; row++) {
          if (trial[row * COLUMNS + column]! !== 0) { top = row; break; }
        }
        const columnHeight = ROWS + HIDDEN - top;
        height += columnHeight;
        for (let row = top + 1; row < ROWS + HIDDEN; row++) {
          if (trial[row * COLUMNS + column]! === 0) holes++;
        }
        if (previous >= 0) bumps += Math.abs(columnHeight - previous);
        previous = columnHeight;
      }
      const value = cleared * 8 - holes * 6 - height * 0.5 - bumps * 0.2;
      if (value > best) {
        best = value;
        bestX = x;
        bestTurn = turn;
      }
    }
  }
  return { x: bestX, turn: bestTurn };
}

// The seven segments of a digit, as the eighth of a cell each occupies. A
// score wants numbers and there is no font here, so they are quads like
// everything else.
const SEGMENTS: readonly (readonly number[])[] = [
  [0, 0, 5, 1], [4, 0, 1, 5], [4, 4, 1, 5], [0, 8, 5, 1],
  [0, 4, 1, 5], [0, 0, 1, 5], [0, 4, 5, 1],
];
// Which of those seven each digit lights, in the order they are listed
// above: top, top right, bottom right, bottom, bottom left, top left,
// middle.
const DIGITS = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];

const MAX_QUADS = 2048;
const quads = new Float32Array(MAX_QUADS * 8);
let count = 0;

function quad(x: number, y: number, w: number, h: number, colour: readonly number[]): void {
  if (count >= MAX_QUADS) return;
  const at = count * 8;
  quads[at] = x;
  quads[at + 1] = y;
  quads[at + 2] = w;
  quads[at + 3] = h;
  quads[at + 4] = colour[0]!;
  quads[at + 5] = colour[1]!;
  quads[at + 6] = colour[2]!;
  quads[at + 7] = colour[3]!;
  count++;
}

function block(x: number, y: number, kind: number): void {
  const colour = COLOURS[kind]!;
  quad(x + 1, y + 1, CELL - 2, CELL - 2, colour);
  // A lighter lip along the top and left, which is the whole of what makes a
  // flat rectangle read as a block.
  quad(x + 1, y + 1, CELL - 2, 3, [1, 1, 1, 0.25]);
  quad(x + 1, y + 1, 3, CELL - 2, [1, 1, 1, 0.18]);
}

/// Where the piece will land, as four edges rather than a filled square: a
/// translucent block reads as one of the stack, which is the one thing the
/// ghost must not look like.
function ghost(x: number, y: number, kind: number): void {
  const c = COLOURS[kind]!;
  const edge: readonly number[] = [c[0]!, c[1]!, c[2]!, 0.55];
  quad(x + 1, y + 1, CELL - 2, 2, edge);
  quad(x + 1, y + CELL - 3, CELL - 2, 2, edge);
  quad(x + 1, y + 1, 2, CELL - 2, edge);
  quad(x + CELL - 3, y + 1, 2, CELL - 2, edge);
}

function number(value: number, x: number, y: number, digits: number): void {
  const text = Math.min(value, 10 ** digits - 1).toString().padStart(digits, " ");
  for (let i = 0; i < digits; i++) {
    const glyph = text[i]!;
    if (glyph === " ") continue;
    const bits = DIGITS[glyph.charCodeAt(0) - 48]!;
    for (let s = 0; s < 7; s++) {
      if ((bits & (1 << s)) === 0) continue;
      const seg = SEGMENTS[s]!;
      quad(x + i * 14 + seg[0]! * 2, y + seg[1]! * 2, seg[2]! * 2, seg[3]! * 2,
        [0.82, 0.86, 0.95, 1]);
    }
  }
}

function preview(kind: number, x: number, y: number): void {
  const small = CELL - 10;
  for (const bit of cellsOf(kind, 0)) {
    const colour = COLOURS[kind + 1]!;
    quad(x + (bit & 3) * small, y + (bit >> 2) * small, small - 2, small - 2, colour);
  }
}

function layout(): void {
  count = 0;
  const wellX = MARGIN;
  const wellY = MARGIN;
  quad(wellX - 3, wellY - 3, COLUMNS * CELL + 6, ROWS * CELL + 6, [0.20, 0.23, 0.32, 1]);
  quad(wellX, wellY, COLUMNS * CELL, ROWS * CELL, [0.05, 0.06, 0.10, 1]);

  for (let y = 0; y < ROWS; y++) {
    for (let x = 0; x < COLUMNS; x++) {
      const kind = board[(y + HIDDEN) * COLUMNS + x]!;
      if (kind !== 0) block(wellX + x * CELL, wellY + y * CELL, kind);
    }
  }

  if (!over) {
    const settles = landing();
    for (const bit of cellsOf(piece, rotation)) {
      const x = pieceX + (bit & 3);
      const gy = settles + (bit >> 2) - HIDDEN;
      if (gy >= 0) ghost(wellX + x * CELL, wellY + gy * CELL, piece + 1);
    }
    for (const bit of cellsOf(piece, rotation)) {
      const x = pieceX + (bit & 3);
      const y = pieceY + (bit >> 2) - HIDDEN;
      if (y >= 0) block(wellX + x * CELL, wellY + y * CELL, piece + 1);
    }
  }

  const panelX = MARGIN * 2 + COLUMNS * CELL;
  quad(panelX, MARGIN, PANEL, ROWS * CELL, [0.08, 0.09, 0.14, 1]);
  number(score, panelX + 14, MARGIN + 16, 7);
  number(level, panelX + 14, MARGIN + 60, 2);
  number(lines, panelX + 14, MARGIN + 104, 3);
  for (let i = 0; i < queue.length; i++) {
    preview(queue[i]!, panelX + 16, MARGIN + 160 + i * 3 * (CELL - 10));
  }
  if (held >= 0) preview(held, panelX + 16, MARGIN + 160 + queue.length * 3 * (CELL - 10) + 20);

  if (paused || over) {
    // A wash over the well rather than a word on it, there being no font.
    quad(wellX, wellY, COLUMNS * CELL, ROWS * CELL, over ? [0.5, 0.05, 0.1, 0.45] : [0, 0, 0, 0.55]);
  }
}

const adapter = await gpu.requestAdapter();
if (adapter === null) throw new Error("WebGPU adapter required");
const device = await adapter.requestDevice({ label: "tetris" });
const window = new Window({ width: WIDTH, height: HEIGHT, title: "ferrits tetris" });
const context = gpu.getContext(window);
const format: GPUTextureFormat = gpu.getPreferredCanvasFormat();
context.configure({ device, format, alphaMode: "opaque" });

const shader = device.createShaderModule({ label: "tetris", code: SHADER });
const pipeline = device.createRenderPipeline({
  label: "tetris",
  layout: "auto",
  vertex: { module: shader },
  fragment: {
    module: shader,
    targets: [{
      format,
      // The ghost and the pause wash are the only transparent things here,
      // and both want the ordinary source-over rule.
      blend: {
        color: { srcFactor: "src-alpha", dstFactor: "one-minus-src-alpha", operation: "add" },
        alpha: { srcFactor: "one", dstFactor: "one-minus-src-alpha", operation: "add" },
      },
    }],
  },
});

const screen = device.createBuffer({ label: "screen", size: 32,
  usage: GPUBufferUsage.UNIFORM | GPUBufferUsage.COPY_DST });
const storage = device.createBuffer({ label: "quads", size: MAX_QUADS * 32,
  usage: GPUBufferUsage.STORAGE | GPUBufferUsage.COPY_DST });
const group = device.createBindGroup({
  layout: pipeline.getBindGroupLayout(0),
  entries: [
    { binding: 0, resource: { buffer: screen } },
    { binding: 1, resource: { buffer: storage } },
  ],
});

let width = window.pixelWidth;
let height = window.pixelHeight;

function fit(): void {
  // One scale for both axes, so a wide window gets bars rather than a
  // stretched board.
  const scale = Math.min(width / WIDTH, height / HEIGHT);
  device.queue.writeBuffer(screen, 0, new Float32Array([
    width, height,
    (width - WIDTH * scale) / 2, (height - HEIGHT * scale) / 2,
    scale, scale, 0, 0,
  ]));
}

fit();

// How many frames a piece takes to fall one row, which is what a level is.
function interval(): number {
  return Math.max(2, 32 - level * 2);
}

let ticks = 0;
let frames = 0;
let wanted: { x: number; turn: number } | null = null;
let lastPiece = -1;
for (; frames < FRAMES; frames++) {
  const frame = await window.nextFrame();
  if (frame === null || window.closed) break;

  for (;;) {
    const event = window.pollEvent();
    if (event === null) break;
    if (event.type !== "keyDown") continue;
    const code = event.code;
    if (code === "Escape" || code === "KeyQ") window.close();
    else if (code === "KeyP") paused = !paused;
    else if (over || paused) continue;
    else if (code === "ArrowLeft") { if (fits(piece, rotation, pieceX - 1, pieceY)) pieceX--; }
    else if (code === "ArrowRight") { if (fits(piece, rotation, pieceX + 1, pieceY)) pieceX++; }
    else if (code === "ArrowDown") { drop(); ticks = 0; score += 1; }
    else if (code === "ArrowUp" || code === "KeyX") rotate(1);
    else if (code === "KeyZ") rotate(-1);
    else if (code === "KeyC") hold();
    else if (code === "Space") {
      const to = landing();
      score += (to - pieceY) * 2;
      pieceY = to;
      settle();
      ticks = 0;
    }
  }
  if (window.closed) break;

  if (window.pixelWidth !== width || window.pixelHeight !== height) {
    width = window.pixelWidth;
    height = window.pixelHeight;
    fit();
  }

  // One step of the plan a frame, so the attract mode is watchable rather
  // than instant: turn, then walk, then let go.
  if (DEMO && !paused && !over) {
    if (wanted === null || piece !== lastPiece) {
      wanted = plan();
      lastPiece = piece;
    }
    if (rotation !== wanted.turn) rotate(1);
    else if (pieceX < wanted.x) { if (fits(piece, rotation, pieceX + 1, pieceY)) pieceX++; }
    else if (pieceX > wanted.x) { if (fits(piece, rotation, pieceX - 1, pieceY)) pieceX--; }
    else {
      const to = landing();
      score += (to - pieceY) * 2;
      pieceY = to;
      settle();
      ticks = 0;
      wanted = null;
    }
  }

  if (!paused && !over && ++ticks >= interval()) {
    ticks = 0;
    drop();
  }

  layout();
  device.queue.writeBuffer(storage, 0, quads, 0, count * 8);

  const encoder = device.createCommandEncoder();
  const pass = encoder.beginRenderPass({
    colorAttachments: [{
      view: context.getCurrentTexture().createView(),
      clearValue: [0.02, 0.02, 0.04, 1],
      loadOp: "clear",
      storeOp: "store",
    }],
  });
  pass.setPipeline(pipeline);
  pass.setBindGroup(0, group);
  pass.draw(6, count);
  pass.end();
  device.queue.submit([encoder.finish()]);
}

console.log(`tetris: ${score} points, ${lines} lines, level ${level}, ${frames} frames${over ? ", topped out" : ""}`);
context.unconfigure();
storage.destroy();
screen.destroy();
window.close();
device.destroy();
