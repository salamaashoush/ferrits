// A callback written with plain parameters against a rest signature takes the
// rest's elements, not the array.
//
// The hint used to answer the rest's own array type at every position past the
// fixed ones, so `(a) => a.length` in a `(...args: string[]) => number` slot
// bound `a` to the packed array and `f("abc")` answered 1 where node answers 3.
// The two entries differ, one taking an array and one an element, and
// `fn_adapter` is what bridges them.

const one: (...args: Array<string>) => number = (a) => a.length;
console.log(one("abc"));

const two: (...args: Array<string>) => number = (a, b) => a.length + b.length;
console.log(two("ab", "cde"));

// A rest of its own still takes the array.
const all: (...args: Array<string>) => number = (...a) => a.length;
console.log(all("a", "b", "c"));

// A fixed parameter before the rest.
const mixed: (tag: string, ...rest: Array<number>) => string = (tag, first) =>
  tag + ":" + first;
console.log(mixed("t", 9, 8));

// Fewer parameters than the call passes, which JavaScript ignores.
const none: (...args: Array<string>) => number = () => 0;
console.log(none("x", "y"));

// `unknown` elements, which is what `Function` packs.
const anyArgs: (...args: Array<unknown>) => unknown = (a) => a;
console.log(anyArgs(7), anyArgs("s"));

// Through a named function, whose value keeps its rest.
function tally(...parts: Array<string>): number {
  return parts.length;
}
const held: (...args: Array<string>) => number = tally;
console.log(held("p", "q"));
