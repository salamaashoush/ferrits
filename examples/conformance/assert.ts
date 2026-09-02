// `node:assert`, whose comparison is emitted where the call is.
//
// The two types are known there, so `strictEqual` on two numbers is one
// comparison and `deepStrictEqual` on a layout is that layout's fields in
// order. Nothing walks a value at run time except a pair that describes
// itself, which is the same boundary `JSON.stringify` draws.
//
// The messages are node's, which is what makes them worth asserting on: a test
// runner reports them and a snapshot sees them. That includes the line diff
// under a structural difference, which is node's own Myers diff over the two
// values inspected with `compact: false` and `sorted: true`. What is still
// this compiler's rather than node's is how deep the inspection goes:
// `ROADMAP.md` names it.
// bun-diverges: bun's `assert.ok(false)` says `false == true` where node quotes
// the source of the call, which is what this compiler does too.
import assert from "node:assert";
import util from "node:util";

function threw(label: string, f: () => void): void {
  try {
    f();
    console.log(label, "-> no throw");
  } catch (e) {
    console.log(label, "->", JSON.stringify((e as Error).message));
  }
}

// The comparisons that pass, which cost a compare and a branch each.
assert.ok(true);
assert.ok(1);
assert.ok("text");
assert.equal(2, 2);
assert.strictEqual("a", "a");
assert.notStrictEqual(1, 2);
assert.notEqual(1, 2);
assert.deepStrictEqual(1, 1);
assert.deepStrictEqual([1, 2, 3], [1, 2, 3]);
assert.deepStrictEqual({ a: 1, b: "x" }, { a: 1, b: "x" });
assert.deepStrictEqual({ a: { b: [1, 2] } }, { a: { b: [1, 2] } });
assert.deepStrictEqual([{ n: 1 }, { n: 2 }], [{ n: 1 }, { n: 2 }]);
assert.notDeepStrictEqual({ a: 1 }, { a: 2 });
assert.notDeepStrictEqual([1, 2], [1, 2, 3]);
assert.match("hello", /ell/);
assert.doesNotMatch("hello", /zzz/);
assert.throws(() => { throw new Error("boom"); });
assert.throws(() => { throw new Error("boom"); }, /boom/);
assert.doesNotThrow(() => { const x = 1 + 1; console.log("no throw:", x); });
assert.ifError(null);
assert.ifError(undefined);
console.log("passing assertions: done");

// The messages, which are node's word for word.
threw("strictEqual", () => assert.strictEqual(1, 2));
threw("strictEqual strings", () => assert.strictEqual("a", "b"));
threw("strictEqual bools", () => assert.strictEqual(true, false));
threw("strictEqual NaN", () => assert.strictEqual(NaN, NaN));
threw("strictEqual zero", () => assert.strictEqual(0, -0));
threw("strictEqual long", () =>
  assert.strictEqual("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "b"));
threw("equal", () => assert.equal(1, 2));
threw("notEqual", () => assert.notEqual(1, 1));
threw("notStrictEqual", () => assert.notStrictEqual(1, 1));
threw("ok", () => assert.ok(false));
threw("ok with message", () => assert.ok(false, "the flag was not set"));
threw("fail", () => assert.fail());
threw("fail with message", () => assert.fail("gave up"));
threw("ifError string", () => assert.ifError("bad"));
threw("match", () => assert.match("abc", /d/));
threw("doesNotMatch", () => assert.doesNotMatch("abc", /b/));
threw("throws nothing", () => assert.throws(() => { /* nothing at all */ }));
threw("doesNotThrow", () => assert.doesNotThrow(() => { throw new Error("x"); }));
threw("throws wrong pattern", () =>
  assert.throws(() => { throw new Error("x"); }, /zzz/));
threw("message under strictEqual", () => assert.strictEqual(1, 2, "counts differ"));
threw("message under equal", () => assert.equal(1, 2, "counts differ"));


// A failure whose message embeds an object, where node inspects both sides
// with `compact: false` and `sorted: true` and prints a line diff between the
// two renderings.
threw("deepStrictEqual objects", () => assert.deepStrictEqual({ a: 1 }, { a: 2 }));
threw("deepStrictEqual arrays", () => assert.deepStrictEqual([1, 2], [1, 3]));
threw("deepStrictEqual nested", () =>
  assert.deepStrictEqual({ a: { b: 1 } }, { a: { b: 2 } }));
threw("deepStrictEqual sizes", () => assert.deepStrictEqual({ a: 1, b: 2 }, { a: 1 }));
threw("deepStrictEqual array grows", () => assert.deepStrictEqual([1], [1, 2, 3]));
threw("deepStrictEqual strings", () => assert.deepStrictEqual({ s: "one" }, { s: "two" }));
threw("partial", () =>
  assert.partialDeepStrictEqual({ a: 1, b: 2 }, { a: 2 }));
threw("partial nested", () =>
  assert.partialDeepStrictEqual({ a: { b: 1, c: 2 } }, { a: { b: 9 } }));
threw("notDeepStrictEqual", () => assert.notDeepStrictEqual({ a: 1 }, { a: 1 }));

// Two renderings with no line in common at all, which is the longest edit
// script there is and the one that walks the frontier off both ends of it.
threw("nothing in common", () => assert.deepStrictEqual({}, { a: 1 }));
threw("both sides replaced", () =>
  assert.deepStrictEqual({ a: 1, b: 2 }, { c: 3, d: 4 }));

// The fields are sorted on their rendered text, so two objects written in
// different orders diff as one object rather than as five changed lines.
threw("sorted fields", () => assert.deepStrictEqual({ z: 1, a: 2 }, { a: 2, z: 3 }));

// A run of identical lines longer than five collapses to `...`, and node says
// above the block that it did.
threw("six the same", () => assert.deepStrictEqual(
  { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7 },
  { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 99 }));
threw("seven the same", () => assert.deepStrictEqual(
  { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8 },
  { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 99 }));
threw("eight the same", () => assert.deepStrictEqual(
  { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9 },
  { a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 99 }));

// Two values that each fit on a line go on one line where they are short
// enough, less the quotes a string rendering added, and stacked otherwise with
// a caret under the first character that differs.
threw("six characters", () => assert.strictEqual("abcdef", "ghijkl"));
threw("stacked strings", () => assert.strictEqual("abcdefghij", "abcdefghik"));
threw("stacked numbers", () => assert.strictEqual(123456789, 987654321));
threw("one is a prefix", () => assert.strictEqual("abcdefghij", "abcdefgh"));

// `assert.strict`, which is the same surface with the loose two made strict.
assert.strict.strictEqual(1, 1);
assert.strict.deepStrictEqual([1], [1]);
threw("strict.notStrictEqual", () => assert.strict.notStrictEqual(3, 3));

// One walk, reached the other way: `util.isDeepStrictEqual` answers where
// `assert.deepStrictEqual` throws, and both are the same emitted comparison.
console.log("isDeepStrictEqual:",
  util.isDeepStrictEqual({ a: [1, 2] }, { a: [1, 2] }),
  util.isDeepStrictEqual({ a: [1, 2] }, { a: [1, 3] }),
  util.isDeepStrictEqual([[1], [2]], [[1], [2]]),
  util.isDeepStrictEqual("a", "a"));

// The comparison a partial one makes: the fields the expected side names, and
// nothing about the rest.
assert.partialDeepStrictEqual({ a: 1, b: 2 }, { a: 1 });
console.log("partial: done");
