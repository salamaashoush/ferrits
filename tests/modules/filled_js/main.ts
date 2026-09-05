// An empty container, and everything that is put into it.
//
// `const seen = []` says nothing about what it holds and neither does the
// position it is bound to, so this compiler refuses it and says which. What
// does say is `seen.push(...)` further down, and in a whole-program compiler
// that write is in hand the way a call site is. `counts` and `unique` are the
// same question asked of a `Map` and a `Set`.
//
// It settles in the rounds that settle a parameter, and for the same reason:
// `seen.push(`${w}=...`)` cannot be typed until `w` has a type, and `w` comes
// from `unique`, which is one of the containers being settled.
import { tally } from "./lib.js";

console.log(tally(["a", "b", "a", "c", "b", "a"]));
