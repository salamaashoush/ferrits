// Fifty balls, gravity, and a wall to lose energy against.
//
// The point of this one is `lib/ray/math.ts`: every line of the physics is
// `Vector2` chaining and none of it allocates, because the escape analysis
// puts the intermediates on the stack. `p = p.add(v.scale(dt))` is the same
// code as writing `px += vx * dt` by hand.

import {
  initWindow, setWindowTitle, closeWindow, windowShouldClose,
  beginDrawing, endDrawing, clearBackground, drawCircleV, drawFPS, drawText,
  drawRectangle, getScreenWidth, getScreenHeight,
  Vector2, Color, frameLoop, setFps,
  RAYWHITE, BLACK, DARKBLUE,
} from "tsllvm:ray";

const W = 900;
const H = 560;

class Ball {
  p: Vector2;
  v: Vector2;
  r: number;
  c: Color;
  constructor(p: Vector2, v: Vector2, r: number, c: Color) {
    this.p = p;
    this.v = v;
    this.r = r;
    this.c = c;
  }
}

const gravity = new Vector2(0, 900);
const balls: Ball[] = [];
for (let i = 0; i < 50; i++) {
  const hue = (i * 7) % 256;
  balls.push(new Ball(
    new Vector2(60 + (i % 10) * 80, 60 + Math.floor(i / 10) * 40),
    new Vector2((i % 7) * 40 - 120, 0),
    8 + (i % 5) * 3,
    new Color(60 + hue % 190, 200 - hue % 150, 120 + (hue * 3) % 130, 255),
  ));
}

function step(b: Ball, dt: number): void {
  b.v = b.v.add(gravity.scale(dt));
  b.p = b.p.add(b.v.scale(dt));
  if (b.p.y > H - b.r) {
    b.p = new Vector2(b.p.x, H - b.r);
    b.v = new Vector2(b.v.x * 0.999, -b.v.y * 0.86);
  }
  if (b.p.x < b.r || b.p.x > W - b.r) {
    b.p = new Vector2(b.p.x < b.r ? b.r : W - b.r, b.p.y);
    b.v = new Vector2(-b.v.x * 0.92, b.v.y);
  }
}

initWindow(W, H, "tsllvm:ray - fifty balls");
setFps(60);

let t = 0;
await frameLoop((dt) => {
  t += dt;
  for (const b of balls) step(b, dt);

  beginDrawing();
  clearBackground(RAYWHITE);
  drawRectangle(0, H - 4, W, 4, DARKBLUE);
  for (const b of balls) drawCircleV(b.p, b.r, b.c);
  drawText(`${balls.length} balls, ${t.toFixed(1)}s`, 12, 12, 20, BLACK);
  drawFPS(W - 90, 12);
  endDrawing();
});

closeWindow();
