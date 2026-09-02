// `import * as m from "./shapes.ts"` and then `m.Issue`, which is how a file
// that would otherwise import a dozen names refers to another file's types.
//
// The names on the right are that file's, so they are looked up there. The
// type arguments are not: `m.Boxed<string>` writes `string` here, in this
// file's scope, which is why the lookup takes the other file rather than the
// resolution moving to it. Moving to it resolved the argument against the
// wrong file's symbols, which is a panic rather than a wrong answer.

import type * as m from "./shapes.ts";
import * as v from "./shapes.ts";

const issue: m.Issue = { code: "too_small", message: "at least 3" };
const sized: m.Sized = { n: 3 };
const boxed: m.Boxed<string> = { held: "s" };
const fold: m.Fold = (s: string): number => s.length;
const thing: v.Thing = new v.Thing(7);

function describe(i: m.Issue, b: m.Boxed<string>): string {
  return i.code + ":" + b.held;
}

console.log(describe(issue, boxed));
console.log(sized.n, fold("abcd"), thing.v);
