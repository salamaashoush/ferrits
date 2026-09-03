// `%TypedArray%.prototype`, which is one surface and not one per width.
//
// The specification has a single `%TypedArray%.prototype` that every width's
// own prototype inherits from, and this table has a single surface for the
// same reason: `Self` and `Elem` make one line serve all nine, so `slice` on a
// `Float64Array` answers a `Float64Array` from the line that also serves
// `Uint8Array`.
//
// Two of these differ from the array method of the same name, and both are
// easy to get wrong by reusing it. `sort` is numeric here and lexicographic
// there, so `[10, 9]` stays put as an array and does not as a typed array.
// And `filter` cannot push: a typed array is fixed length, so it is filled to
// the receiver's length and cut back to what it kept, where an array grows a
// slot at a time.

const a = new Int32Array(6);
a[0] = 5;
a[1] = 1;
a[2] = 4;
a[3] = 1;
a[4] = 9;
a[5] = 2;

console.log("join    ", a.join("-"));
console.log("toString", a.toString());
console.log("lastIndex", a.lastIndexOf(1), a.lastIndexOf(7), a.indexOf(1));

// The copying pair leaves the receiver alone and the in-place pair does not,
// which is the whole of what distinguishes them.
console.log("toReversed", a.toReversed().join(","), "src", a.join(","));
console.log("toSorted  ", a.toSorted().join(","), "src", a.join(","));
console.log("with      ", a.with(0, 99).join(","), "src", a.join(","));

// Numeric, which `[10, 9].sort()` is not.
const order = new Int32Array(3);
order[0] = 10;
order[1] = 9;
order[2] = 100;
console.log("numeric ", order.toSorted().join(","), [10, 9, 100].sort().join(","));

const inplace = new Int32Array(4);
inplace[0] = 3;
inplace[1] = 1;
inplace[2] = 4;
inplace[3] = 2;
inplace.reverse();
console.log("reverse ", inplace.join(","));
inplace.sort();
console.log("sort    ", inplace.join(","));

// Overlapping ranges, which is why this is a `memmove` and not a `set` of a
// `slice`, and why the element size has to reach it.
const moved = new Int16Array(6);
moved[0] = 1;
moved[1] = 2;
moved[2] = 3;
moved[3] = 4;
moved[4] = 5;
moved[5] = 6;
moved.copyWithin(0, 3);
console.log("copyWithin", moved.join(","));

// The callback half. `map` answers the receiver's own width rather than an
// array of whatever the callback returned, which is what lets every one of
// these be a line of the table.
console.log("map     ", a.map((v) => v * 2).join(","));
console.log("filter  ", a.filter((v) => v % 2 === 1).join(","));
console.log("some    ", a.some((v) => v > 4), a.some((v) => v > 9));
console.log("every   ", a.every((v) => v > 0), a.every((v) => v > 1));
console.log("find    ", a.find((v) => v > 3), a.find((v) => v > 99));
console.log("findIdx ", a.findIndex((v) => v > 3), a.findIndex((v) => v > 99));
console.log("findLast", a.findLast((v) => v < 4), a.findLastIndex((v) => v < 4));

let walked = "";
a.forEach((v, i) => {
  walked += `${i}:${v} `;
});
console.log("forEach ", walked.trim());

// The accumulator is the callback's to decide, which is why these two are the
// only members here the table cannot spell.
console.log("reduce  ", a.reduce((acc, v) => acc + v, 0));
console.log("reduceIx", a.reduce((acc, v, i) => acc + v * i, 0));
console.log("reduceR ", a.reduce((s, v) => s + String(v), ""), a.reduceRight((s, v) => s + String(v), ""));

// Every one of them again at a float width, where the element is a double and
// the loop that walks it binds one. All of these truncated while the traversal
// held its element as an integer.
const f = new Float32Array(4);
f[0] = 0.5;
f[1] = 1.5;
f[2] = 2.5;
f[3] = 3.5;
console.log("f join  ", f.join(","));
console.log("f map   ", f.map((v) => v + 0.25).join(","));
console.log("f filter", f.filter((v) => v > 1).join(","));
console.log("f find  ", f.find((v) => v > 2), f.findLast((v) => v < 3));
console.log("f reduce", f.reduce((acc, v) => acc + v, 0));
console.log("f sorted", f.toSorted().join(","), f.toReversed().join(","));

// NaN sorts last and -0 sorts before +0, neither of which falls out of a
// comparison.
const odd = new Float64Array(4);
odd[0] = NaN;
odd[1] = 2.5;
odd[2] = -0;
odd[3] = 0;
console.log("f order ", odd.toSorted().join(","));

// The one member here that refuses rather than clamps: `with` has to answer an
// array of the same length, so an index outside it has no answer at all.
try {
  a.with(99, 1);
  console.log("with oob", "no throw");
} catch {
  console.log("with oob", "threw");
}

// A string conversion is not the join a slot-per-element helper would do: a
// view's element is its own width, so every one of these but the eight-byte
// case used to read past the element it was on.
console.log("str i8  ", String(new Int8Array([-5, 7])));
console.log("str u8  ", String(new Uint8Array([108, 97])));
console.log("str i16 ", String(new Int16Array([-500, 7])));
console.log("str u32 ", String(new Uint32Array([5, 7])));
console.log("str f32 ", String(new Float32Array([1.5, 2])));
console.log("str f64 ", String(new Float64Array([1.5, 2])));
console.log("str big ", String(new BigInt64Array(2)));
console.log("str none", JSON.stringify(String(new Uint8Array(0))));
console.log("template", `${new Uint8Array([1, 2])}`);
