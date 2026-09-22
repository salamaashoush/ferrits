// A union of classes is a tagged pointer, and the count has to follow it.
//
// Two shapes, each of which freed memory that was still in use. Wrapping a
// fresh object as a union hands the pointer to the sum, whose release frees
// what it points at, so the object cannot be one the escape analysis left in
// the frame. Storing one union into a field of another is a re-tag, which
// answers the same allocation, so the store has to take a reference.

class Gradient {
  stops: Uint8Array;
  constructor(stops: Uint8Array) { this.stops = stops; }
  get size(): number { return this.stops.length; }
}

class Pattern {
  tile: Uint8Array;
  constructor(tile: Uint8Array) { this.tile = tile; }
  get size(): number { return this.tile.length; }
}

function sizeOf(paint: Gradient | Pattern): number {
  return paint.size;
}

// The field itself out through the union, rather than a number a getter
// worked out: what the frame allocation freed was the array, and a body
// that never hands one back never touches it.
function bytesOf(paint: Gradient | Pattern): Uint8Array {
  return paint instanceof Gradient ? paint.stops : paint.tile;
}

class Context {
  private _paint: Gradient | Pattern | null = null;

  set style(value: string | Gradient | Pattern) {
    if (typeof value === "string") {
      this._paint = null;
      return;
    }
    this._paint = value;
  }

  get style(): string | Gradient | Pattern {
    if (this._paint === null) return "none";
    return this._paint;
  }

  get held(): number {
    const paint = this._paint;
    return paint === null ? 0 : paint.size;
  }
}

// A fresh object straight into a union parameter, which is where the frame
// allocation used to go.
console.log(sizeOf(new Gradient(new Uint8Array(8))));
console.log(sizeOf(new Pattern(new Uint8Array(3))));
console.log(bytesOf(new Gradient(new Uint8Array(7))).length);
console.log(bytesOf(new Pattern(new Uint8Array(6))).length);

// And kept past the call, so a release of the frame shows rather than a
// pointer into it being read once and let go.
const kept = bytesOf(new Gradient(new Uint8Array(9)));
kept[0] = 42;
console.log(kept.length, kept[0]);

// The same through a union that a local names first.
const asUnion: Gradient | Pattern = new Pattern(new Uint8Array(11));
console.log(bytesOf(asUnion).length);

// The same through a local, and through a union that carries a string too.
const gradient = new Gradient(new Uint8Array(5));
console.log(sizeOf(gradient));

const ctx = new Context();
ctx.style = gradient;
console.log(ctx.held, ctx.style === gradient);
ctx.style = "#ff0000";
console.log(ctx.held, ctx.style);
ctx.style = new Pattern(new Uint8Array(2));
console.log(ctx.held);

// The gradient the context let go of is still this frame's.
console.log(gradient.stops.length);

// Enough turns that a double free or a leak shows rather than hides.
let total = 0;
for (let i = 0; i < 2000; i++) {
  const paint: Gradient | Pattern =
    (i & 1) === 0 ? new Gradient(new Uint8Array(4)) : new Pattern(new Uint8Array(6));
  ctx.style = paint;
  total += ctx.held + sizeOf(paint) + bytesOf(paint).length;
}
console.log(total);
