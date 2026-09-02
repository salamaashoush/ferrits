// A package that keeps its declarations in a tree of their own, which is what
// `tsc --declarationDir` produces and what Hono, and most of npm, publishes:
// `dist/index.js` beside `dist/types/index.d.ts` rather than beside
// `dist/index.d.ts`.
//
// Two things had to be true. The `exports` map names both halves, and asking
// for the type half means asking with the `types` condition: one resolver
// configured to find code answers the `.js` to both questions, so the
// declaration was never paired with anything.
//
// And nothing inside the package is named by a specifier that map can answer.
// `dist/index.js` reaches `./inner.js` relatively, and TypeScript's algorithm
// looks for `dist/inner.d.ts`, which a parallel tree does not have. The pair
// the entry resolved to says where the other tree is, and every file inside
// differs by the same one directory. Of the thirteen files behind Hono's
// published surface, nine are internals it does not export at all.
import { greet, width, Counter, Tag } from "acme";

console.log(greet("world"));
console.log(width("abcd"));

// A class is the same pair: `dist/index.js` writes `constructor(start)` and
// `bump(by)` with no types, and the declaration next tree over has them.
const c = new Counter(10);
console.log(c.bump(5), c.n);

// `unused` in `dist/inner.js` is exported and never called, so no call site
// says what its parameter is. Only the declaration does, and reaching it is
// the whole of what this fixture is for.

// A declaration reaching another declaration is the mirror of the same
// problem: inside `dist/types` every relative specifier lands on a `.d.ts`, so
// a value read across one of those edges had no code behind it and was
// "declared here but its implementation is not compiled". The code is the same
// path under the other root.
console.log(new Tag("release").name);
