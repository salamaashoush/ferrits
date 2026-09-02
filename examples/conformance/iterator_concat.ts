// `Iterator.from` and `Iterator.concat`, the two statics.
//
// tsc-diverges: TS2339
// tsc-diverges: TS7006
//
// tsc 7.0.2 has no `Iterator.concat` in any library it ships, not even
// `esnext`, so every call reads as a missing property and the callback
// parameter it would have typed reads as an implicit `any`. `Math.sumPrecise`
// and `Iterator.zip` are in the same position: a finished proposal reaches the
// engines before it reaches the type definitions. Both codes come off when a
// lib has the member, and a declared code that stops firing fails this gate,
// so neither can rot into a blanket suppression.
//
// They are a file of their own rather than lines in `iterators.ts` for exactly
// that reason: `TS2339` is a common code, and declaring it across a file that
// exercises the whole helper surface would stop checking most of it.

// `Iterator.from` is the entry point to the helpers and `Iterator.concat` is
// ES2026's Iterator Sequencing. An iterator here is a snapshot the runtime
// already built, so a concatenation is the elements joined and one snapshot
// taken rather than a cursor per source.
console.log("from   ", Iterator.from([10, 20]).toArray().join(","));
console.log("concat ", Iterator.concat([1, 2], [3, 4, 5]).toArray().join(","));
console.log("one    ", Iterator.concat([7]).toArray().join(","));
console.log("three  ", Iterator.concat([1], [2], [3]).toArray().join(","));
console.log("chained", Iterator.concat([1, 2], [3, 4]).filter((x) => x > 2).toArray().join(","));
console.log("spread ", [...Iterator.concat(["x"], ["y"])].join(","));

// A source that is itself an iterator contributes what it has not given out
// yet, which is the same rule the chain above follows.
const partly = [1, 2, 3, 4].values();
console.log("partly ", partly.take(2).toArray().join(","));
console.log("joined ", Iterator.concat(partly, [9]).toArray().join(","));
console.log("iters  ", Iterator.concat(Iterator.from(["p"]), Iterator.from(["q"])).toArray().join(","));

// No arguments is the empty iterator, and the type written at the call is what
// says of what: there is no argument to read it from.
console.log("none   ", Iterator.concat<number>().toArray().length);
