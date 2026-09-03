// tsllvm-refuses: are not merged into it yet
//
// The augmentation everybody actually writes: an interface merged into one a
// module already exports, which adds nothing at run time. Clean under `tsc`
// and it runs under node and bun, so this is a gap rather than a divergence,
// and `NEXT-EXTEND.md`'s item 2 says it is the half to build first. The same
// refusal covers `declare module "./lib.ts"` over a file in the graph, which
// is the shape a middleware package is typed with.
declare module "node:path" {
  interface ParsedPath {
    extra?: string;
  }
}

import { sep } from "node:path";

console.log(sep);
