// `string` is every key, which is what `keyof` a record is, and `never` is
// none: `Omit<T, keyof T & keyof U>` over two records is `Omit<T, string>`,
// nothing of `T`, and `Pick` of it is `T`. Effect's `Struct.Assign` and
// `Types.Simplify` reach both.
type Fields = { readonly [k: string]: number };
type Kept = Pick<Fields, string>;
type Dropped = Omit<Fields, string>;
type None_ = Pick<{ a: number }, never>;
type All = Omit<{ a: number; b: string }, never>;
const kept: Kept = { x: 1, y: 2 };
const dropped: Dropped = {};
const none: None_ = {};
const all: All = { a: 1, b: "b" };
console.log(Object.keys(kept).length, Object.keys(dropped).length, Object.keys(none).length, all.a, all.b);
