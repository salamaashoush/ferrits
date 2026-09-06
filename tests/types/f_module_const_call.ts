// A `const` holding a function, called through a namespace import. The export
// list carries a `func` for a declaration and a `var` for one of these, and
// this path knew only the first, so `Ns.f(x)` read as "`f` is not a function".
// Effect's whole public surface is `export const map: { ... } = internal.map`
// reached as `Effect.map(...)`.
//
// The call is the indirect one any function value gets, and both halves decide
// that with the same helper so neither reaches for a name the export list does
// not carry.
import * as L from "./f_module_const_call_lib.ts";

console.log(L.inc(1), L.twice(3), L.decl(9));

const held: (x: number) => number = L.twice;
console.log(held(5));
