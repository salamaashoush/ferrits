// A generic name read as a value rather than called. A slot holds one closure
// with one entry, so what goes in it is the body compiled at the widest each
// parameter admits, which is the same erasure the annotation beside it already
// gets: `export const fromOption: <A>(self: Option<A>) => Array<A> =
// Option.toArray` is the shape and Effect writes 201 of them. Before this the
// bare name read as an undefined symbol and the namespace one said the name
// had to be imported by name, which it already was.
import * as L from "./g_fn_as_value_lib.ts";
import { first } from "./g_fn_as_value_lib.ts";

const viaNamespace: <A>(xs: ReadonlyArray<A>) => A = L.first;
const viaName: <A>(xs: ReadonlyArray<A>) => A = first;
const counted: <A>(xs: ReadonlyArray<A>) => number = L.count;

function apply<T>(
  f: (xs: ReadonlyArray<unknown>) => T,
  xs: ReadonlyArray<unknown>,
): T {
  return f(xs);
}

console.log(apply(viaNamespace, [1, 2, 3]));
console.log(apply(viaName, ["a", "b"]));
console.log(apply(counted, [1, 2, 3]));
