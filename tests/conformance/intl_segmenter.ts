// `Intl.Segmenter`, which is ICU's break iterator, and the second surface a
// table read out of node could not have reached: the boundaries are the rules,
// and node exposes only their answers.
//
// The granularity is written at the call like every other option here, and it
// is in the *type* rather than only in the object, because it decides the
// shape of what comes back: a word segment carries `isWordLike` and a grapheme
// or sentence one does not carry the key at all.
//
// `segment` answers node's own object rather than an array. It is walked, it
// answers `containing`, and both go through the same array the runtime builds:
// a `Segments` is the input and the boundaries over it, and the offsets are
// ICU's own, which are already the indices node reports because ICU counts
// UTF-16 and so does a string's `length` here.

const words = new Intl.Segmenter("en", { granularity: "word" });
const text = "Hello, world! 123";
const segs = words.segment(text);

for (const s of segs) {
  console.log(s.index, JSON.stringify(s.segment), s.isWordLike);
}

// The same walk as a spread, which is the same array behind it.
console.log(JSON.stringify([...words.segment("a b")]));

// A grapheme is what a person calls a character, which is not a code point:
// a combining pair is one and so is an emoji built out of several.
const graphemes = new Intl.Segmenter("en", { granularity: "grapheme" });
console.log([...graphemes.segment("áé👍")].map((g) => g.segment).join("|"));
console.log([...graphemes.segment("áé👍")].length);

// A sentence keeps its trailing space, which is the standard's own rule and
// is what makes the pieces join back into the input.
const sentences = new Intl.Segmenter("en", { granularity: "sentence" });
const parts = [...sentences.segment("One. Two! Three?")];
console.log(parts.map((p) => JSON.stringify(p.segment)).join(","));
console.log(parts.map((p) => p.segment).join("") === "One. Two! Three?");

// `containing`, which is the same record and nothing where the index is
// outside the input.
console.log(JSON.stringify(segs.containing(7)));
console.log(JSON.stringify(segs.containing(0)));
console.log(segs.containing(999) === undefined);

// The locale decides the boundaries, which is the whole point of the surface:
// Japanese has no spaces and the break iterator is a dictionary over it.
const ja = new Intl.Segmenter("ja", { granularity: "word" });
console.log([...ja.segment("私は学生です")].map((s) => s.segment).join("|"));
const th = new Intl.Segmenter("th", { granularity: "word" });
console.log([...th.segment("สวัสดีชาวโลก")].map((s) => s.segment).join("|"));

// The index is UTF-16, which is what a program would slice the input with.
const astral = words.segment("a 👍 b");
for (const s of astral) {
  console.log(s.index, JSON.stringify(s.segment));
}

console.log(Intl.Segmenter.supportedLocalesOf(["ja", "th", "zz"]).join(","));
