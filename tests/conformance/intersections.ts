// `A & B`, which is one layout holding both sets of fields.
//
// The same merge `interface B extends A` does, and the same rule about a name
// in both: one layout has one slot for a name, so the two sides have to agree
// about its type. The order is the left side's names then the right side's,
// which is what `Object.keys` and `JSON.stringify` print.
//
// `Array.from({ length: n })` is here too, because it is the other place a
// program writes an object whose only job is to be read at compile time: the
// object never exists at run time and what is emitted is the allocation
// `new Array<T>(n)` is. `examples/divergent/array_holes.ts` records what a
// slot nothing wrote reads back as.

interface Point { x: number; y: number }
interface Labelled { label: string }

type Marked = Point & Labelled;

const marked: Marked = { x: 1, y: 2, label: "origin" };
console.log(JSON.stringify(marked));
console.log(Object.keys(marked).join(","));

// An interface and a type literal, which is the form an options bag takes.
function render(opts: Point & { scale?: number }): string {
  return `${opts.x},${opts.y}@${opts.scale ?? 1}`;
}
console.log(render({ x: 3, y: 4, scale: 2 }));
console.log(render({ x: 5, y: 6 }));

// Two type literals, neither of them named.
type Pair = { first: string } & { second: number };
const pair: Pair = { first: "a", second: 2 };
console.log(JSON.stringify(pair), pair.first, pair.second);

// Three of them, and a name repeated with the same type on two sides.
type Three = Point & Labelled & { x: number; extra: boolean };
const three: Three = { x: 7, y: 8, label: "l", extra: false };
console.log(JSON.stringify(three), Object.keys(three).length);

// `Array.from` over a length, over a set, and over a string.
const row: number[] = Array.from({ length: 4 });
row[0] = 9;
row[3] = 1;
console.log(row.length, row[0], row[3]);

const words: string[] = Array.from({ length: 2 });
words[0] = "one";
words[1] = "two";
console.log(words.join("-"));

const seen = new Set<number>([3, 1, 2, 3]);
console.log(Array.from(seen).join(","), Array.from(seen).length);
console.log(Array.from("abc").join("."));
