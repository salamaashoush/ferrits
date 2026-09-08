// A signature with type parameters of its own, on a value, in three
// spellings. `const f: <T>(x: T) => T = (x) => x` and a `const` whose
// annotation is one call signature over an arrow are declarations: the
// annotation is the signature and the arrow is the body, the split a `.d.ts`
// over a plain body already is, and a call compiles the body again against
// what it was handed the way a generic `function`'s does. So a literal of
// layouts wider than the bound goes in as itself, and an array of numbers
// is not boxed. An annotation of several signatures is a value with one
// entry, compiled at the bounds; a call through it binds the parameters
// from the arguments, types them against what that settled, and answers
// the instantiated result, and the arguments have to fit the entry.
interface Wide { readonly kind: string; readonly weight: number; readonly extra: boolean }
interface Narrow { readonly kind: string }
type Fields = { readonly [k: string]: Narrow };

const id: <T>(x: T) => T = (x) => x;

const describe: {
  <const F extends Fields>(tag: string, fields: F): { readonly tag: string; readonly count: number }
} = (tag: string, fields: Fields) => ({ tag, count: Object.keys(fields).length });

const label = ((tag: string, fields?: Fields): string | { tag: string; count: number } =>
  fields === undefined ? tag : { tag, count: Object.keys(fields).length }) as {
  <const F extends Fields>(tag: string, fields: F): { readonly tag: string; readonly count: number }
  <S extends string>(tag: S): S
};

// A member of an object, reached by a path of its own.
const pick: { either: <A>(x: A, y: A, first: boolean) => A } = {
  either: (x, y, first) => (first ? x : y),
};

// A curried factory, which is how Effect writes every one: the outer call is
// compiled per call, and the closure it answers has a signature with type
// parameters of its own, so the inner call compiles the outer function again
// with those bound as well and takes the closure that instance returns. The
// implementation's `: any` is the position's answer, typed against it rather
// than trusted.
interface Made<F> { readonly id: string; readonly tag: string; readonly fields: F }
const make: {
  <Self>(id: string): { <const F extends Fields>(tag: string, fields: F): Made<F> }
} = (id: string) => (tag: string, fields: Fields): any => ({ id, tag, fields });

const w: Wide = { kind: "w", weight: 2, extra: true };
const n: number = id(3);
const s: string = id("s");
const xs: number[] = id([1, 2, 3]);
const d = describe("t", { a: w, b: { kind: "n" } });
const l = label("u", { a: { kind: "x" }, b: { kind: "n" } });
const only = label("just");
const chosen: number = pick.either(7, 8, false);
const m = make<number>("first")("t", { a: w, b: { kind: "n" } });
console.log(n + 1, s, xs.length, d.tag, d.count, l.tag, l.count, only.length, chosen);
console.log(m.id, m.tag, m.fields.a.weight, m.fields.b.kind);
