// ferrits-refuses: carries its granularity in the type here
//
// `Intl.Segmenter` is the one of the nine that has no type to stand for. The
// granularity decides the shape of what `segment` answers, a word segment
// carrying an `isWordLike` the other two do not, so `Ty::Segmenter` carries it
// and the bare name names two types rather than one. TypeScript has one
// interface here because its `segment` answers one interface whatever the
// granularity was; this compiler lays the record out, so it cannot.
//
// What a program writes instead is the construction, which gives the value its
// type: `x_intl_annotations.ts` is the seven that do resolve.

const count = (s: Intl.Segmenter, text: string): number => {
  let n = 0;
  for (const _ of s.segment(text)) n += 1;
  return n;
};

console.log(count(new Intl.Segmenter("en", { granularity: "word" }), "one two"));
