// The measurement the chaining API in `lib/@ferrits/math/` rests on.
//
// `Vector2` and `Color` are ordinary TypeScript classes rather than rows in
// `ty::BUILTINS`, and the reason is that the escape analysis puts every
// intermediate on the stack: `a.add(b).scale(0.5)` costs what the raw scalars
// cost. If that ever stops being true, the right answer is to fix the escape
// analysis, not to grow `addInPlace` variants -- so it is pinned rather than
// remembered.
//
// `alloc_base.ts` beside this imports the same module and runs no loop. The
// gate compares the two: the colour palette is the same allocations in both,
// and anything the loop adds is the regression. Counting them raw rather than
// comparing read the palette as a regression that was not there.
//
// The check is sensitive, which was established rather than assumed: a value
// that genuinely escapes -- assigned to a module-level binding through a
// function, so it outlives the frame -- takes the count from 26 to 27, while
// the chaining below leaves it at 26. Pushing one into an array does *not*,
// because `ts_array_push_slot` stores a value class inline; that is a property
// worth knowing and not a hole in the measurement.
import { Vector2 } from "@ferrits/math/linear";
import { Color } from "@ferrits/math/colors";

let sx = 0;
let sy = 0;
let sc = 0;
const b = new Vector2(3, 4);
for (let i = 0; i < 100000; i++) {
  const v = new Vector2(i, i + 1).add(b).scale(0.5).subtract(b).negate();
  sx += v.x;
  sy += v.y;
  sc += new Color(i % 256, 128, 64, 255).fade(0.5).withAlpha(200).rgba;
}
console.log(sx, sy, sc);
