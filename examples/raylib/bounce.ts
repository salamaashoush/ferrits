// Fifty balls, gravity, and a wall to lose energy against.
//
// The point of this one is `lib/ray/math.ts`: every line of the physics is
// `Vector2` chaining and none of it allocates, because the escape analysis
// puts the intermediates on the stack. `p = p.add(v.scale(dt))` is the same
// code as writing `px += vx * dt` by hand.

import { window, draw, frame, setFps } from "@ferrits/raylib";
import { Vector2, Rectangle } from "@ferrits/math/linear";
import { Color, RAYWHITE, BLACK, DARKBLUE } from "@ferrits/math/colors";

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

window.open(W, H, "fifty balls");

let t = 0;
await frame((dt) => {
  t += dt;
  for (const b of balls) step(b, dt);

  draw.clear(RAYWHITE);
  draw.rect(new Rectangle(0, H - 4, W, 4), DARKBLUE);
  for (const b of balls) draw.circle(b.p, b.r, b.c);
  draw.text(`${balls.length} balls, ${t.toFixed(1)}s`, new Vector2(12, 12), { size: 20 });
  draw.fps(new Vector2(W - 90, 12));

  if (window.shouldClose) window.close();
});
