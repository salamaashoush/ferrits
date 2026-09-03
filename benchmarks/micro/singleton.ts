// A method on a module-level singleton, handed an object out of a module-level
// array. `draw.rect(RECTS[i], colour)` is the shape, and it is what the
// graphics sugar costs over the raw binding.
//
// Both of those are read out of a binding written once before the program
// runs, so counting either buys nothing: the binding holds its reference for
// the whole run and the value cannot go while the call is in it. The frame
// below emitted 48 counting operations, then 20 once the singleton was
// borrowed, and emits none now the rectangle out of the array is borrowed
// too: 1.11 billion instructions retired, then 530 million, now 235 million,
// and 27 ms, then 13, now 12.
class Rect {
  x: number;
  y: number;
  w: number;
  h: number;
  constructor(x: number, y: number, w: number, h: number) {
    this.x = x;
    this.y = y;
    this.w = w;
    this.h = h;
  }
}

class Painter {
  total = 0;
  rect(r: Rect, k: number): void {
    this.total = this.total + r.x + r.y * k + r.w + r.h;
  }
}

const painter = new Painter();
const rects = [
  new Rect(1, 2, 3, 4),
  new Rect(5, 6, 7, 8),
  new Rect(9, 1, 2, 3),
  new Rect(4, 5, 6, 7),
];

// A function rather than the loop body, because a module-level binding a
// function reads is a global and one only the top level reads is a local.
function frame(k: number): void {
  painter.rect(rects[0]!, k);
  painter.rect(rects[1]!, k);
  painter.rect(rects[2]!, k);
  painter.rect(rects[3]!, k);
}

const N = 5000000;
const start = Date.now();
for (let i = 0; i < N; i++) frame(1);
console.log("singleton:" + (Date.now() - start));
console.log("check:" + painter.total);
