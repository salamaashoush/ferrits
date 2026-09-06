// tsllvm-refuses: an object type is not a pattern this matches yet
//
// A conditional whose pattern is an object type carrying `infer`. `tsc`
// matches this: it reads the overload set against the two call signatures and
// answers `[number, string]`. This does not, and says which shape it is.
//
// It says so rather than taking the false arm, which is what the walk does for
// a *position* inside a pattern it does read. That is a no, and a no is an
// answer; a pattern whose shape it cannot read at all is not knowing, and the
// false arm there would be a wrong type where `tsc` has a right one.
//
// Effect's `Effectify` is this shape with ten call signatures, and it used to
// report once per `infer` inside it, naming the `infer` rather than the
// pattern: 125 messages about positions the program wrote correctly, and 24
// where one per pattern is what there is to say.

type FromOverloads<T> = T extends {
  (a: infer A): infer R;
  (a: infer A, b: number): infer R;
}
  ? A
  : "no match";

declare const f: {
  (a: number): string;
  (a: number, b: number): string;
};

const a: FromOverloads<typeof f> = 1;
console.log(a);
