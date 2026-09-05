// Two tagged values compared with each other, which is not the same question
// as a tagged value compared with one of its members.
//
// A sum is a pointer with the tag in its low three bits, and two of the five
// slots allocate: a `number` keeps a cell because it needs all sixty-four
// bits, and an object with no member to name it goes into a described box. So
// `const a: unknown = 5` and `const b: unknown = 5` were two cells, and
// comparing the words asked where each widening had put its value rather than
// what it had put there. Every line below answered `false` before the
// comparison started reading the slot.
//
// It is felt through a collection rather than through `===`: a key widened at
// `set` and again at `get` is two boxes, so a `Map<unknown, V>` lost every
// number it was given and a `WeakMap<object, V>` every object.

const five: unknown = 5;
const alsoFive: unknown = 2 + 3;
const notFive: unknown = 6;
console.log("number  ", five === alsoFive, five === notFive);

// A string is a pointer already, so this one was right; it is here because the
// fix must not break it, two equal strings built separately being equal by
// their bytes and not by their addresses.
const word: unknown = "ab" + "c";
const sameWord: unknown = "abc";
console.log("string  ", word === sameWord, word === ("abd" as unknown));

// An object has no member of `unknown` to name it, so both sides are boxes.
// Two boxes over one object are that object; two over different ones are not.
const point = { x: 1, y: 2 };
const twin = { x: 1, y: 2 };
const boxed: object = point;
const boxedAgain: object = point;
const other: object = twin;
console.log("object  ", boxed === boxedAgain, boxed === other);

// `NaN` is not itself under `===` and is itself under `SameValueZero`, which
// is the one place the comparison a collection looks a key up by differs from
// the operator. Both go through the same slot.
const nan: unknown = Number.NaN;
const nanAgain: unknown = Number.NaN;
const zero: unknown = 0;
const minusZero: unknown = -0;
console.log("edges   ", nan === nanAgain, zero === minusZero);

// A bigint is a value and not an address: `10n` and `5n + 5n` are two objects
// and one number, which the box has to see through the same way the operator
// does on the bare type.
const big: unknown = 10n;
const bigAgain: unknown = 5n + 5n;
console.log("bigint  ", big === bigAgain, big === (11n as unknown));

// Two differently-typed sums hand their members different tags, so the
// comparison cannot be the tag's. It is the kind's, and the kinds agree.
const wide: unknown = "shared";
const narrow: string | number = "shared";
console.log("across  ", wide === narrow, wide === (7 as string | number));

// A collection keyed by one. This is where the divergence was reachable
// without writing a comparison at all.
const byValue = new Map<unknown, string>();
byValue.set(5, "five");
byValue.set("abc", "letters");
byValue.set(Number.NaN, "not a number");
console.log("map     ", byValue.get(2 + 3), byValue.get("ab" + "c"), byValue.get(Number.NaN));

const seen = new Set<unknown>();
seen.add(5);
seen.add(2 + 3);
seen.add("abc");
seen.add("ab" + "c");
console.log("set     ", seen.size);

const weak = new WeakMap<object, number>();
weak.set(point, 7);
console.log("weakmap ", weak.get(point), weak.has(twin));

// A scan is the third place a sum is compared. `includes` scans by
// `SameValueZero` and `indexOf` by `===`, which differ over `NaN` alone.
const values: unknown[] = [1, "two", point, Number.NaN];
console.log("scan    ", values.includes("two"), values.includes(point), values.indexOf(1));
console.log("nan scan", values.includes(Number.NaN), values.indexOf(Number.NaN));
