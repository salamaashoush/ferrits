// The rest of `Array.prototype`, one line of output per member.
//
// Every one of these used to be a compile error naming the method, so what
// this file is for is that they now answer what node answers rather than
// something close to it. Three of them are places where "close" is easy and
// wrong: `splice` moves the removed elements into the array it hands back
// rather than copying them, `with` raises where every other index in the
// surface clamps, and `copyWithin` over a counted element type has to retain
// before it overwrites or a block copied over itself frees what it is reading.
//
// `flat` takes its depth as a literal because the depth *is* the result type;
// a computed one is refused, which is checked in `examples/` rather than here
// because a refusal is not something node can be compared against.

const n = [3, 1, 2];
const s = ["a", "b", "c"];

// --- the two searches that run backwards ---
console.log(n.findLast((x) => x > 1), n.findLastIndex((x) => x > 1));
console.log(s.findLast((x) => x < "c"), s.findLastIndex((x) => x < "c"));
console.log(n.findLast((x) => x > 99), n.findLastIndex((x) => x > 99));

// --- the accumulator from the other end ---
console.log(n.reduceRight((acc, x) => acc + String(x), ""));
console.log(s.reduceRight((acc, x) => acc + x, "|"));

// --- flattening, at each depth the type can name ---
console.log([[1], [2, 3], []].flat().join(","));
console.log([[["a"]], [["b"]]].flat(2).join(","));
console.log([[1], [2]].flat(1).length, ([] as number[][]).flat().length);
console.log(n.flatMap((x) => [x, x * 10]).join(","));
// A callback answering one value rather than an array has nothing to flatten,
// which is the same member and a different lowering.
console.log(n.flatMap((x) => x * 2).join(","));

// --- change by copy: the receiver is untouched every time ---
console.log(n.toReversed().join(","), n.join(","));
console.log(n.toSorted((a, b) => a - b).join(","), n.join(","));
console.log(s.toSorted().join(","), s.join(","));
console.log(n.with(0, 9).join(","), n.join(","));
console.log(s.with(-1, "z").join(","), s.join(","));
console.log([1, 2, 3, 4].toSpliced(1, 2).join(","));
console.log([1, 2, 3, 4].toSpliced(1, 2, 8, 9, 10).join(","));

// `with` is the one index here that raises rather than clamping.
try {
  [1, 2].with(5, 0);
} catch (e) {
  console.log("with:", (e as Error).name);
}
try {
  [1, 2].with(-5, 0);
} catch (e) {
  console.log("with:", (e as Error).name);
}

// --- splice, which both answers and changes ---
const cut = [1, 2, 3, 4, 5];
console.log(cut.splice(1, 2).join(","), cut.join(","));
const put = [1, 2, 3];
console.log(put.splice(1, 1, 8, 9).join(","), put.join(","));
const tail = [1, 2, 3];
console.log(tail.splice(1).join(","), tail.join(","));
const grow = ["a"];
console.log(grow.splice(0, 0, "x", "y").length, grow.join(","));

// A payload of counted elements, where moving a reference and copying one are
// different things and only one of them is right.
const words = ["one", "two", "three", "four"];
const taken = words.splice(1, 2);
console.log(taken.join(","), words.join(","), taken.length + words.length);

// --- copyWithin, including the overlap and the counted case ---
console.log([1, 2, 3, 4, 5].copyWithin(0, 3).join(","));
console.log([1, 2, 3, 4, 5].copyWithin(1, 3, 4).join(","));
console.log([1, 2, 3, 4, 5].copyWithin(0, -2).join(","));
console.log(["a", "b", "c", "d"].copyWithin(0, 2).join(","));
console.log(["a", "b", "c", "d"].copyWithin(1, 0, 3).join(","));

// --- the three iterators ---
console.log([...n.keys()].join(","));
console.log([...n.values()].join(","));
console.log(JSON.stringify([...n.entries()]));
console.log([...s.entries()].map(([i, v]) => `${i}${v}`).join(","));
for (const [i, v] of s.entries()) {
  if (i === 1) console.log("entry", i, v);
}

// --- `at`, which counts from the end where an index does not ---
console.log(n.at(0), n.at(-1), n.at(3), n.at(-4));
console.log(s.at(-1), s.at(99));

// --- the static that is an array literal under another name ---
console.log(Array.of(1, 2, 3).join(","), Array.of("x").length);
