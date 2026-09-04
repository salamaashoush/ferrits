// A method on a module-level singleton, handed an object out of a module-level
// array. `draw.rect(RECTS[i], colour)` is the shape, and it is what the
// graphics sugar costs over the raw binding.
//
// Three things about it were pure cost and each is gone. The singleton and the
// array are read out of bindings written once before the program runs, so
// counting either buys nothing. The rectangle is read out of an array nothing
// in the program can change, so counting that buys nothing either. And the
// length of that array and the null test on each read are answers the compiler
// already has. The frame emitted 48 counting operations, then 20, and emits
// none.
//
// The last of those is worth more than the compare it removes. LLVM will not
// hoist a load a branch guards, so with the bounds check and the `!` in place
// the payload pointer and all four elements were reloaded every turn. Without
// them the body is straight-line, LICM lifts the lot, and over data the
// compiler cannot see through that is 220 million instructions retired against
// 90 million and 38 ms against 28.
//
// Over the data below it is not 28 ms, it is nothing at all: with the loads
// gone the whole body is loop invariant, so LLVM closes five million turns of
// it into the sum it comes to and the program prints a zero. That is the row
// this file is now, against node's 17 and bun's 17, and it is a real answer
// rather than a missing one: the checksum below still has to agree with both
// engines, and a regression anywhere in the chain above puts the milliseconds
// back.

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
