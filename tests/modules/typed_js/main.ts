// A declaration and the implementation beside it are a pair, not alternatives.
// Resolution answers twice: node's algorithm for the file that runs, and
// TypeScript's for the file that describes it. `lib.js` has no annotations, so
// its parameters take their types from `lib.d.ts`, and the code that is
// compiled is still `lib.js`.
//
// Taking the declaration *instead of* the implementation is what used to
// happen, and it made a JavaScript package impossible to call into: the code
// was found and thrown away, and the error said the implementation was not
// compiled.
//
// A class is the same pair. `lib.js` writes `constructor(start)` and
// `bump(by)`, which a declaration describes as fully as it describes a
// function, and reading it is what `class_typed_by` does.
import { add, greet, VERSION, Counter, pair, readA } from "./lib.js";

// A declaration with nothing beside it is types and nothing else, which still
// resolves and still contributes no code.
import type { Point } from "./shapes";

console.log(add(20, 22));
console.log(greet("world"));
console.log(VERSION);

const p: Point = { x: 3, y: 4 };
console.log(p.x + p.y);

const c = new Counter(40);
console.log(c.bump(2));
console.log(c.doubled);
console.log(c.count);

console.log(pair("a", "b").join("-"));

// `Big` holds everything `Small` names and holds it at a different offset,
// `Z` sorting before `a`.
interface Big {
  Z: string;
  a: number;
}
const big: Big = { Z: "q", a: 7 };
console.log(readA(big));
console.log(pair(big, big).length);
