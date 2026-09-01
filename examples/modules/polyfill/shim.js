// The shape every polyfill bundle that ships is written in. It is the same
// feature test `examples/modules/runtime/main.ts` writes as an `if`, put
// through a minifier: the arms become `&&`, `||` and `?:`, and the guard on a
// method becomes `in` over a prototype.
//
// None of this runs. Each test is a constant here, so the patch beside it is
// the dead side of an operator and is never walked, never typed and never
// built. A member this compiler does not have would be walked instead, and
// assigning to a prototype is a compile error naming it.
"trimStart" in String.prototype ||
  (String.prototype.trimStart = String.prototype.trimLeft);
"trimEnd" in String.prototype || (String.prototype.trimEnd = String.prototype.trimRight);
"finally" in Promise.prototype || (Promise.prototype.finally = function () {});
"padStart" in String.prototype || (String.prototype.padStart = function () {});

// The global object, both directions and all three operators.
"Bun" in globalThis && (globalThis.bunOnly = 1);
typeof Deno !== "undefined" && Deno.serve();
globalThis.EdgeRuntime && globalThis.EdgeRuntime.waitUntil(0);
typeof window !== "undefined" && window.addEventListener("load", 0);

export const runtime = typeof Bun !== "undefined" ? "bun" : "node";
export const ready = true;
