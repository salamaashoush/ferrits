// A conditional whose pattern is an object type carrying `infer` in two call
// signatures. `tsc` reads the overload set against them and answers `number`,
// and so does this: the check stage decides the conditional, which is the
// shape of Effect's `Effectify` with ten call signatures.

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
