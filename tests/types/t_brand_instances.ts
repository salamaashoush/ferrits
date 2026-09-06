// Two instantiations of one generic interface are one field list, so a value
// of either sits in a slot declared as the other. A member whose computed key
// nothing could name *yet* broke that: the name comes from a `declare const`
// in another file, a file read before that one dropped the member, and the
// layout was kept. Effect's `Effect` was then four fields where it was read
// early and seven where it was read late.
//
// The instantiation around such a member is provisional now, the way one
// around a base with no members already was, so the walk builds it again.
import type { brand, other } from "./t_brand_instances_lib.ts";

interface Variance<A, E> {
  readonly _A: (a: A) => void;
  readonly _E: (e: E) => void;
}

interface Eff<A, E = never> {
  readonly [brand]?: Variance<A, E>;
  readonly [other]?: number;
  readonly tag: string;
}

function take(e: Eff<number, never>): string {
  return e.tag;
}

function make(): Eff<number, string> {
  return { tag: "x" };
}

console.log(take(make()));
