// The shaped layer's shape: a method handing its argument on to a function
// reached through `import * as`, and reading a field of its own that nothing
// rewrites. `tex.draw(new Vector2(x, y))` in `ferrits:raylib` is this, and it
// cost twice per sprite: the argument was heap-allocated, because a call
// through a namespace resolved to no body and so kept everything it was
// handed, and the field was counted across a call that could not have
// replaced it. `run.sh` holds the first to no allocation and the second to
// no counting in the method's own code.
import * as ns from "./handed_ns.ts";
import { Vector2, Raw } from "./handed_ns.ts";

class Texture {
  readonly raw: Raw;
  constructor(raw: Raw) { this.raw = raw; }
  draw(at: Vector2, opts?: { scale: number }): void {
    if (opts === undefined) {
      ns.place(this.raw, at, 1);
      return;
    }
    ns.place(this.raw, at, opts.scale);
  }
}

const N = 5000000;
const tex = new Texture(new Raw(7));
const start = Date.now();
for (let i = 0; i < N; i++) tex.draw(new Vector2(i, i + 1));
console.log("handed:" + (Date.now() - start));
console.log("check:" + ns.total());
