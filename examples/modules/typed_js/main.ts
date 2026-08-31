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
import { add, greet, VERSION } from "./lib.js";

// A declaration with nothing beside it is types and nothing else, which still
// resolves and still contributes no code.
import type { Point } from "./shapes";

console.log(add(20, 22));
console.log(greet("world"));
console.log(VERSION);

const p: Point = { x: 3, y: 4 };
console.log(p.x + p.y);
