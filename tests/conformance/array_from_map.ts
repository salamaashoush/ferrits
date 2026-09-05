// `Array.from(x, f)`, whose second argument is the map node applies per
// element with the index beside it.
//
// It used to be read by neither half of this compiler, so it was silently
// dropped: `Array.from([5, 6], (v, i) => v * 100 + i)` came back `5,6` and
// `Array.from({ length: 4 }, (_, i) => i)` came back `0,0,0,0`. A wrong answer
// rather than a refusal, which is the one thing this compiler is not allowed
// to produce.
//
// The answer's element type is what the *callback* answers rather than what
// the source holds, which is why both halves had to learn it: the checker
// reads the callback's return and the builder writes the loop.

// The `{ length: n }` form, which has no source to read at all: node hands the
// callback `undefined` and the index, and that is what makes this idiom a
// range rather than a map.
console.log(Array.from({ length: 4 }, (_, i) => i).join(","));
console.log(Array.from({ length: 3 }, (_, i) => "n" + i).join(","));
console.log(Array.from({ length: 0 }, (_, i) => i).length);

// Every source shape, mapped.
console.log(Array.from([5, 6, 7], (v, i) => v * 100 + i).join(","));
console.log(Array.from("xyz", (c, i) => c.toUpperCase() + i).join(","));
console.log(Array.from(new Set<number>([4, 5]), (v, i) => v + i).join(","));
console.log(Array.from(new Float64Array([1.5, 2.5]), (v, i) => v + i).join(","));
const table = new Map<string, number>([["a", 1], ["b", 2]]);
console.log(Array.from(table.keys(), (k, i) => k + i).join(","));

// A callback taking only the value, which is one fewer parameter than the call
// site builds and is what every other method on this loop already allows.
console.log(Array.from([1, 2, 3], (v) => v * 2).join(","));

// An answer whose element is not the source's, including one that is itself an
// array.
console.log(Array.from([1, 2], (v) => [v, v]).map((p) => p.join("-")).join(","));
console.log(Array.from([1, 2, 3], (v) => v > 1).join(","));

// And the unmapped forms, which are what they always were.
console.log(Array.from([1, 2]).join(","), Array.from("ab").join("|"));
console.log(Array.from({ length: 2 }).length);
