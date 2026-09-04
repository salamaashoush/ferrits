// What a module-level array nothing in the program can change lets the code
// around it stop doing, and every way of not being one.
//
// The binding is written once and no name it travels under is ever pushed to,
// popped from, spliced, truncated or stored through. So its length is what the
// literal said and every slot holds what the literal put there. A `length` read
// is that number, and an element out of it is never the null pointer, which is
// what the test `a[i]!` compiles to asks.
//
// Neither is visible from here, which is the point: this file exists to say
// that folding both changes nothing a program can see. What it would cost to
// get either wrong is a length that disagrees with the array or a null read as
// an object, so every shape below that is *not* frozen is here too.
//
// A function reading a binding is what makes it a module-level one; a binding
// only the top level reads is an ordinary local.

class P { x: number; constructor(x: number) { this.x = x; } }

// The shape it is for: read four times, changed never.
const RECTS: P[] = [new P(10), new P(20), new P(30), new P(40)];
function sum(): number {
  return RECTS[0]!.x + RECTS[1]!.x + RECTS[2]!.x + RECTS[3]!.x;
}
console.log("frozen:", sum(), RECTS.length);

// A variable index past either end still answers the absence, the bounds check
// being a real test where the index is not a constant.
function at(i: number): string {
  const v = RECTS[i];
  return v === undefined ? "none" : String(v.x);
}
console.log("bounds:", at(0), at(3), at(4), at(-1));

// An element type that admits the absence, where a slot really can hold it.
const MAYBE: (P | undefined)[] = [new P(1), undefined, new P(3)];
function maybeAt(i: number): string {
  const v = MAYBE[i];
  return v === undefined ? "none" : String(v.x);
}
console.log("optional:", maybeAt(0), maybeAt(1), maybeAt(2), MAYBE.length);

// Stored past the end, which grows the array and leaves the slots between as
// the absence. A store through an index is what says this one is not frozen.
const GROWN: string[] = ["a", "b"];
function grownAt(i: number): string {
  const v = GROWN[i];
  return v === undefined ? "none" : v;
}
GROWN[4] = "e";
console.log("grown:", grownAt(0), grownAt(2), grownAt(4), GROWN.length);

// `new Array(n)` says how many and nothing about what is in them.
const BLANK: string[] = new Array<string>(3);
function blankAt(i: number): string {
  const v = BLANK[i];
  return v === undefined ? "none" : v;
}
console.log("blank:", blankAt(0), blankAt(2), BLANK.length);

// A literal built from a spread is as long as its sources turned out to be,
// which is not a number the literal carries.
const HEAD: string[] = ["a", "b"];
const SPREAD: string[] = [...HEAD, "c", ...HEAD];
function spreadLen(): number { return SPREAD.length; }
function spreadAt(i: number): string { return SPREAD[i]!; }
console.log("spread:", spreadLen(), spreadAt(0), spreadAt(2), spreadAt(4));

// Shortened after the reads, so neither its length nor its slots are settled.
const SHRUNK: string[] = ["a", "b", "c"];
function shrunkLen(): number { return SHRUNK.length; }
console.log("shrunk:", shrunkLen());
SHRUNK.pop();
console.log("shrunk:", shrunkLen(), SHRUNK[2] === undefined);

// Strings rather than objects, which is the same pointer question.
const NAMES: string[] = ["alpha", "beta", "gamma"];
function name(i: number): string { return NAMES[i]!; }
console.log("names:", name(0), name(2), NAMES.length);

// Numbers, where a slot has no spare bit pattern for the absence and so no
// element load can claim anything.
const SIZES: number[] = [1.5, 2.5, 3.5];
function size(i: number): number { return SIZES[i]!; }
console.log("sizes:", size(0), size(2), SIZES.length);
