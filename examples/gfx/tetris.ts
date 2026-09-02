// Tetris, with sound nobody had to record and particles.
//
// The sound is the interesting part: there are no audio files here. Every
// effect is a WAV built byte by byte in TypeScript and handed to
// `Wave.fromMemory`, which is raylib's own decoder reading a buffer this
// program wrote. A square wave with an envelope on it is four lines, and it
// means the example runs from a clone with no assets beside it.
//
// The particles are the other half: a burst per cleared cell, integrated with
// the same `Vector2` chaining the physics example uses, and drawn as one
// `draw.rect` each. Two hundred of them at once is nothing on a GPU and the
// chaining allocates nothing.
//
//     tsllvm run examples/gfx/tetris.ts
//
//     left / right   move          z / up   rotate
//     down           soft drop     space    hard drop
//     c              hold          p        pause

import {
  window, draw, frame, input, Key, audio, Sound, Wave,
  Vector2, Rectangle, Color,
  BLACK, WHITE, RAYWHITE, DARKGRAY, GRAY, LIGHTGRAY,
} from "tsllvm:gfx";

// ------------------------------------------------------------------ sound

/// A WAV file in memory: 16-bit mono PCM, which is the simplest thing raylib's
/// own loader reads. Written here rather than shipped as a file so the example
/// needs nothing beside it.
function wav(samples: Int16Array, rate: number): Uint8Array {
  const bytes = samples.length * 2;
  const out = new Uint8Array(44 + bytes);
  const put = (at: number, s: string): void => {
    for (let i = 0; i < s.length; i++) out[at + i] = s.charCodeAt(i);
  };
  const u32 = (at: number, v: number): void => {
    out[at] = v & 255;
    out[at + 1] = (v >> 8) & 255;
    out[at + 2] = (v >> 16) & 255;
    out[at + 3] = (v >> 24) & 255;
  };
  const u16 = (at: number, v: number): void => {
    out[at] = v & 255;
    out[at + 1] = (v >> 8) & 255;
  };
  put(0, "RIFF");
  u32(4, 36 + bytes);
  put(8, "WAVEfmt ");
  u32(16, 16);          // the size of this header
  u16(20, 1);           // PCM, uncompressed
  u16(22, 1);           // one channel
  u32(24, rate);
  u32(28, rate * 2);    // bytes per second
  u16(32, 2);           // bytes per frame
  u16(34, 16);          // bits per sample
  put(36, "data");
  u32(40, bytes);
  for (let i = 0; i < samples.length; i++) {
    const v = samples[i]!;
    out[44 + i * 2] = v & 255;
    out[44 + i * 2 + 1] = (v >> 8) & 255;
  }
  return out;
}

const RATE = 22050;

/// A note. `sweep` bends the pitch over its length, which is the difference
/// between a bleep and a whoosh; `square` gives it the harmonics that make it
/// sound like a game and not a tuning fork.
function tone(freq: number, ms: number, opts: {
  sweep?: number; square?: boolean; volume?: number; noise?: number;
} = {}): Sound {
  const n = Math.floor((RATE * ms) / 1000);
  const s = new Int16Array(n);
  const sweep = opts.sweep ?? 1;
  const volume = opts.volume ?? 0.35;
  const noise = opts.noise ?? 0;
  let phase = 0;
  for (let i = 0; i < n; i++) {
    const t = i / n;
    // Attack over the first 2%, then an exponential decay: a sample that
    // starts at full amplitude clicks, and one that stops dead clicks again.
    const env = Math.min(1, t * 50) * Math.exp(-3.5 * t);
    phase += ((freq * (1 + (sweep - 1) * t)) * 2 * Math.PI) / RATE;
    let v = Math.sin(phase);
    if (opts.square === true) v = v >= 0 ? 0.7 : -0.7;
    if (noise > 0) v = v * (1 - noise) + (Math.random() * 2 - 1) * noise;
    s[i] = Math.round(v * env * volume * 32767);
  }
  const w = Wave.fromMemory(".wav", wav(s, RATE));
  const sound = w.toSound();
  w.unload();
  return sound;
}

// -------------------------------------------------------------- the pieces

// Each piece as its four rotations, four cells each, in a 4x4 box. Written out
// rather than rotated at run time: the offsets are what makes an I-piece kick
// the way players expect, and a formula gets them subtly wrong.
const PIECES: number[][][] = [
  // I
  [[0, 1, 1, 1, 2, 1, 3, 1], [2, 0, 2, 1, 2, 2, 2, 3],
   [0, 2, 1, 2, 2, 2, 3, 2], [1, 0, 1, 1, 1, 2, 1, 3]],
  // J
  [[0, 0, 0, 1, 1, 1, 2, 1], [1, 0, 2, 0, 1, 1, 1, 2],
   [0, 1, 1, 1, 2, 1, 2, 2], [1, 0, 1, 1, 0, 2, 1, 2]],
  // L
  [[2, 0, 0, 1, 1, 1, 2, 1], [1, 0, 1, 1, 1, 2, 2, 2],
   [0, 1, 1, 1, 2, 1, 0, 2], [0, 0, 1, 0, 1, 1, 1, 2]],
  // O
  [[1, 0, 2, 0, 1, 1, 2, 1], [1, 0, 2, 0, 1, 1, 2, 1],
   [1, 0, 2, 0, 1, 1, 2, 1], [1, 0, 2, 0, 1, 1, 2, 1]],
  // S
  [[1, 0, 2, 0, 0, 1, 1, 1], [1, 0, 1, 1, 2, 1, 2, 2],
   [1, 1, 2, 1, 0, 2, 1, 2], [0, 0, 0, 1, 1, 1, 1, 2]],
  // T
  [[1, 0, 0, 1, 1, 1, 2, 1], [1, 0, 1, 1, 2, 1, 1, 2],
   [0, 1, 1, 1, 2, 1, 1, 2], [1, 0, 0, 1, 1, 1, 1, 2]],
  // Z
  [[0, 0, 1, 0, 1, 1, 2, 1], [2, 0, 1, 1, 2, 1, 1, 2],
   [0, 1, 1, 1, 1, 2, 2, 2], [1, 0, 0, 1, 1, 1, 0, 2]],
];

const COLOURS = [
  new Color(45, 210, 230, 255),   // I
  new Color(60, 110, 230, 255),   // J
  new Color(240, 150, 40, 255),   // L
  new Color(240, 215, 60, 255),   // O
  new Color(80, 220, 110, 255),   // S
  new Color(180, 90, 220, 255),   // T
  new Color(235, 70, 90, 255),    // Z
];

const COLS = 10;
const ROWS = 20;
const CELL = 30;

// ------------------------------------------------------------- particles

class Particle {
  p: Vector2;
  v: Vector2;
  life: number;
  size: number;
  c: Color;
  constructor(p: Vector2, v: Vector2, life: number, size: number, c: Color) {
    this.p = p;
    this.v = v;
    this.life = life;
    this.size = size;
    this.c = c;
  }
}

const gravity = new Vector2(0, 900);
let particles: Particle[] = [];

function burst(at: Vector2, c: Color, count: number): void {
  for (let i = 0; i < count; i++) {
    const a = Math.random() * Math.PI * 2;
    const speed = 60 + Math.random() * 260;
    particles.push(new Particle(
      at.clone(),
      Vector2.fromAngle(a).scale(speed),
      0.5 + Math.random() * 0.5,
      2 + Math.random() * 4,
      c,
    ));
  }
}

function stepParticles(dt: number): void {
  for (const q of particles) {
    q.v = q.v.add(gravity.scale(dt));
    q.p = q.p.add(q.v.scale(dt));
    q.life -= dt;
  }
  particles = particles.filter((q) => q.life > 0);
}

// ------------------------------------------------------------- the board

// `-1` is empty; anything else is the index of the piece that filled it, which
// is also its colour.
const board: number[] = new Array(COLS * ROWS).fill(-1);

let piece = 0;
let rot = 0;
let px = 3;
let py = 0;
let hold = -1;
let heldThisPiece = false;
let bag: number[] = [];
let score = 0;
let lines = 0;
let level = 1;
let over = false;
let paused = false;
let fall = 0;

/// The seven-bag randomiser, which is what every modern Tetris uses: each set
/// of seven contains one of each piece, so a drought of I-pieces cannot happen.
function nextPiece(): number {
  if (bag.length === 0) {
    bag = [0, 1, 2, 3, 4, 5, 6];
    for (let i = bag.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      const t = bag[i]!;
      bag[i] = bag[j]!;
      bag[j] = t;
    }
  }
  return bag.pop()!;
}

function cells(p: number, r: number): number[] {
  return PIECES[p]![r & 3]!;
}

function fits(p: number, r: number, x: number, y: number): boolean {
  const c = cells(p, r);
  for (let i = 0; i < 8; i += 2) {
    const cx = x + c[i]!;
    const cy = y + c[i + 1]!;
    if (cx < 0 || cx >= COLS || cy >= ROWS) return false;
    if (cy >= 0 && board[cy * COLS + cx]! >= 0) return false;
  }
  return true;
}

function spawn(): void {
  piece = nextPiece();
  rot = 0;
  px = 3;
  py = -1;
  heldThisPiece = false;
  if (!fits(piece, rot, px, py)) {
    over = true;
    sounds.over.play();
  }
}

function lockPiece(): void {
  const c = cells(piece, rot);
  for (let i = 0; i < 8; i += 2) {
    const cx = px + c[i]!;
    const cy = py + c[i + 1]!;
    if (cy >= 0) board[cy * COLS + cx] = piece;
  }
  sounds.lock.play();
  clearLines();
  spawn();
}

function clearLines(): void {
  let cleared = 0;
  for (let y = ROWS - 1; y >= 0; y--) {
    let full = true;
    for (let x = 0; x < COLS; x++) {
      if (board[y * COLS + x]! < 0) { full = false; break; }
    }
    if (!full) continue;
    cleared++;
    // A burst per cell, in the colour that was there, before the row goes.
    for (let x = 0; x < COLS; x++) {
      const at = new Vector2(originX + x * CELL + CELL / 2, originY + y * CELL + CELL / 2);
      burst(at, COLOURS[board[y * COLS + x]!]!, 7);
    }
    // Everything above falls one row.
    for (let yy = y; yy > 0; yy--) {
      for (let x = 0; x < COLS; x++) board[yy * COLS + x] = board[(yy - 1) * COLS + x]!;
    }
    for (let x = 0; x < COLS; x++) board[x] = -1;
    y++;   // the same row again, now holding what fell into it
  }
  if (cleared === 0) return;
  lines += cleared;
  score += [0, 100, 300, 500, 800][cleared]! * level;
  level = 1 + Math.floor(lines / 10);
  (cleared === 4 ? sounds.tetris : sounds.clear).play();
}

function tryMove(dx: number, dy: number): boolean {
  if (!fits(piece, rot, px + dx, py + dy)) return false;
  px += dx;
  py += dy;
  return true;
}

/// Rotate, and if the wall is in the way try shifting aside: without these
/// kicks a piece against the edge simply refuses to turn, which feels broken.
function tryRotate(dir: number): void {
  const r = (rot + dir + 4) & 3;
  for (const kick of [0, -1, 1, -2, 2]) {
    if (fits(piece, r, px + kick, py)) {
      rot = r;
      px += kick;
      sounds.rotate.play();
      return;
    }
  }
}

function ghostY(): number {
  let y = py;
  while (fits(piece, rot, px, y + 1)) y++;
  return y;
}

// ------------------------------------------------------------- the drawing

const originX = 40;
const originY = 40;

function cellRect(x: number, y: number): Rectangle {
  return new Rectangle(originX + x * CELL + 1, originY + y * CELL + 1, CELL - 2, CELL - 2);
}

function drawPiece(p: number, r: number, x: number, y: number, alpha: number): void {
  const c = cells(p, r);
  const colour = alpha < 1 ? COLOURS[p]!.fade(alpha) : COLOURS[p]!;
  for (let i = 0; i < 8; i += 2) {
    const cy = y + c[i + 1]!;
    if (cy < 0) continue;
    draw.rect(cellRect(x + c[i]!, cy), colour, { rounded: 0.15 });
  }
}

function drawMini(p: number, at: Vector2, label: string): void {
  draw.text(label, at.subtract(new Vector2(0, 22)), { size: 16, color: LIGHTGRAY });
  if (p < 0) return;
  const c = cells(p, 0);
  for (let i = 0; i < 8; i += 2) {
    draw.rect(new Rectangle(at.x + c[i]! * 18, at.y + c[i + 1]! * 18, 16, 16),
              COLOURS[p]!, { rounded: 0.2 });
  }
}

// ---------------------------------------------------------------- the game

audio.open();

const sounds = {
  move: tone(220, 40, { square: true, volume: 0.18 }),
  rotate: tone(420, 55, { square: true, sweep: 1.3, volume: 0.2 }),
  lock: tone(150, 70, { volume: 0.3, noise: 0.25 }),
  drop: tone(90, 120, { sweep: 0.4, volume: 0.35, noise: 0.15 }),
  clear: tone(520, 220, { sweep: 2.2, square: true, volume: 0.3 }),
  tetris: tone(380, 420, { sweep: 3.5, square: true, volume: 0.4 }),
  hold: tone(660, 60, { square: true, volume: 0.2 }),
  over: tone(300, 700, { sweep: 0.25, volume: 0.4 }),
};

const WIDTH = originX * 2 + COLS * CELL + 190;
const HEIGHT = originY * 2 + ROWS * CELL;

window.open(WIDTH, HEIGHT, "tetris");
spawn();

// Repeat rates, so holding left slides rather than stepping once.
let repeat = 0;
const DAS = 0.16;     // before the first repeat
const ARR = 0.045;    // between repeats after that

await frame((dt) => {
  if (input.pressed(Key.P)) paused = !paused;

  if (!over && !paused) {
    // Movement, with delayed auto-shift.
    const dir = input.axis(Key.Left, Key.Right);
    if (dir !== 0) {
      if (input.pressed(Key.Left) || input.pressed(Key.Right)) {
        if (tryMove(dir, 0)) sounds.move.play();
        repeat = -DAS;
      } else {
        repeat += dt;
        while (repeat >= ARR) {
          repeat -= ARR;
          if (!tryMove(dir, 0)) break;
        }
      }
    } else {
      repeat = 0;
    }

    if (input.pressed(Key.Up) || input.pressed(Key.X)) tryRotate(1);
    if (input.pressed(Key.Z)) tryRotate(-1);

    if (input.pressed(Key.C) && !heldThisPiece) {
      const was = hold;
      hold = piece;
      heldThisPiece = true;
      sounds.hold.play();
      if (was < 0) {
        spawn();
        heldThisPiece = true;
      } else {
        piece = was;
        rot = 0;
        px = 3;
        py = -1;
      }
    }

    if (input.pressed(Key.Space)) {
      const target = ghostY();
      score += (target - py) * 2;
      // A burst along the bottom of where it landed, which is what a hard drop
      // should feel like.
      const c = cells(piece, rot);
      for (let i = 0; i < 8; i += 2) {
        burst(new Vector2(originX + (px + c[i]!) * CELL + CELL / 2,
                          originY + (target + c[i + 1]!) * CELL + CELL),
              COLOURS[piece]!, 5);
      }
      py = target;
      sounds.drop.play();
      lockPiece();
      fall = 0;
    }

    // Gravity, faster every level, and faster still while down is held.
    const speed = input.down(Key.Down) ? 0.03 : Math.max(0.05, 0.8 - (level - 1) * 0.06);
    fall += dt;
    while (fall >= speed) {
      fall -= speed;
      if (!tryMove(0, 1)) {
        lockPiece();
        break;
      }
      if (input.down(Key.Down)) score += 1;
    }
  }

  if (over && input.pressed(Key.Enter)) {
    board.fill(-1);
    score = 0;
    lines = 0;
    level = 1;
    hold = -1;
    bag = [];
    over = false;
    particles = [];
    spawn();
  }

  stepParticles(dt);

  // -------------------------------------------------------------- render
  draw.clear(new Color(24, 26, 32, 255));

  const well = new Rectangle(originX, originY, COLS * CELL, ROWS * CELL);
  draw.rect(well, new Color(16, 17, 22, 255));
  for (let x = 1; x < COLS; x++) {
    draw.line(new Vector2(originX + x * CELL, originY),
              new Vector2(originX + x * CELL, originY + ROWS * CELL),
              new Color(255, 255, 255, 10));
  }
  for (let y = 1; y < ROWS; y++) {
    draw.line(new Vector2(originX, originY + y * CELL),
              new Vector2(originX + COLS * CELL, originY + y * CELL),
              new Color(255, 255, 255, 10));
  }

  for (let y = 0; y < ROWS; y++) {
    for (let x = 0; x < COLS; x++) {
      const v = board[y * COLS + x]!;
      if (v >= 0) draw.rect(cellRect(x, y), COLOURS[v]!, { rounded: 0.15 });
    }
  }

  if (!over) {
    drawPiece(piece, rot, px, ghostY(), 0.22);
    drawPiece(piece, rot, px, py, 1);
  }

  for (const q of particles) {
    draw.rect(new Rectangle(q.p.x, q.p.y, q.size, q.size), q.c.fade(q.life));
  }

  draw.rect(well, WHITE, { stroke: new Color(70, 74, 86, 255), thickness: 2 });

  // The panel.
  const panelX = originX + COLS * CELL + 26;
  draw.text("SCORE", new Vector2(panelX, originY), { size: 14, color: GRAY });
  draw.text(`${score}`, new Vector2(panelX, originY + 18), { size: 26, color: WHITE });
  draw.text("LINES", new Vector2(panelX, originY + 60), { size: 14, color: GRAY });
  draw.text(`${lines}`, new Vector2(panelX, originY + 78), { size: 22, color: WHITE });
  draw.text("LEVEL", new Vector2(panelX, originY + 116), { size: 14, color: GRAY });
  draw.text(`${level}`, new Vector2(panelX, originY + 134), { size: 22, color: WHITE });

  drawMini(bag.length > 0 ? bag[bag.length - 1]! : -1,
           new Vector2(panelX, originY + 200), "NEXT");
  drawMini(hold, new Vector2(panelX, originY + 300), "HOLD");

  draw.text("space  drop", new Vector2(panelX, HEIGHT - 76), { size: 12, color: DARKGRAY });
  draw.text("z / up rotate", new Vector2(panelX, HEIGHT - 60), { size: 12, color: DARKGRAY });
  draw.text("c      hold", new Vector2(panelX, HEIGHT - 44), { size: 12, color: DARKGRAY });

  if (paused || over) {
    draw.rect(new Rectangle(0, 0, WIDTH, HEIGHT), new Color(0, 0, 0, 170));
    draw.textCentred(over ? "GAME OVER" : "PAUSED",
                     new Vector2(WIDTH / 2, HEIGHT / 2 - 20),
                     { size: 40, color: WHITE });
    if (over) {
      draw.textCentred(`${score} points, ${lines} lines`,
                       new Vector2(WIDTH / 2, HEIGHT / 2 + 26),
                       { size: 18, color: LIGHTGRAY });
      draw.textCentred("enter to play again",
                       new Vector2(WIDTH / 2, HEIGHT / 2 + 54),
                       { size: 14, color: GRAY });
    }
  }

  if (window.shouldClose) window.close();
});

console.log(`${score} points, ${lines} lines, level ${level}`);
