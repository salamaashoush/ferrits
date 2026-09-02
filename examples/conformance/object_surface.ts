// tsc-diverges: TS2845 -- `0 === -0` is `true` at run time in every engine, and
// tsc calls the comparison one that "will always return 'false'". It reads the
// two as the literal types `0` and `-0` and takes them for different values,
// which is the one place its literal types and the language disagree. The line
// is here because that comparison is exactly what `Object.is` differs from.
//
// `Object.is` and the list of an object's own property names.
//
// `Object.is` is the one comparison in the language that is not `===`, and it
// differs in exactly two places: NaN is the same value as itself, and the two
// zeroes are not the same value as each other. Both are bit patterns rather
// than comparisons, which is why neither falls out of the operator.

console.log(Object.is(1, 1), Object.is(1, 2));
console.log(Object.is(NaN, NaN), NaN === NaN);
console.log(Object.is(0, -0), 0 === -0);
console.log(Object.is(-0, -0), Object.is(0, 0));

// Through a binding rather than a literal, which is where the number's
// representation has to have kept the sign it was written with.
const zero = 0;
const minus = -0;
console.log(Object.is(zero, minus), Object.is(minus, minus));
console.log(Object.is(1 / minus, -Infinity));

console.log(Object.is("a", "a"), Object.is("a", "b"));
console.log(Object.is(true, true), Object.is(true, false));

// Every own property here is enumerable, there being no way in this subset to
// define one that is not, so these two answer the same list in the same order.
const rec = { b: 1, a: 2, c: 3 };
console.log(Object.getOwnPropertyNames(rec).join(","));
console.log(Object.keys(rec).join(","));
console.log(Object.getOwnPropertyNames(rec).length === Object.keys(rec).length);

// `Object.hasOwn`, which a layout answers three ways. A name written out is
// decided at compile time from the field list; a name computed is a search of
// that list; and a layout with an optional property carries a word saying
// which of them this object was actually given, so neither answer is a
// constant there.
console.log(Object.hasOwn(rec, "a"), Object.hasOwn(rec, "z"));
const which = "b";
console.log(Object.hasOwn(rec, which), Object.hasOwn(rec, which + "b"));

const partial: { x?: number; y: number } = { y: 2 };
const whole: { x?: number; y: number } = { x: 1, y: 2 };
console.log(Object.hasOwn(partial, "x"), Object.hasOwn(partial, "y"));
console.log(Object.hasOwn(whole, "x"), Object.hasOwn(whole, "y"));
const key = "x";
console.log(Object.hasOwn(partial, key), Object.hasOwn(whole, key));

// A record's entries are its properties, so it answers from its table.
const table: Record<string, number> = { one: 1, two: 2 };
console.log(Object.hasOwn(table, "one"), Object.hasOwn(table, "three"));
