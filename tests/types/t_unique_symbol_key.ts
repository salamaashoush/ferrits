// A `unique symbol` is a brand: a name that is a property key and nothing
// else. Every property key here is a string, so the answer is a spelling no
// identifier and no string a program writes can collide with, one per
// declaration, which is what `unique` means. Before this the interface was
// refused at the key and the declaration at its annotation.
//
// The symbol is never a value here, and it cannot be: `declare const` defines
// nothing at run time, so node has no binding to read either, and `Symbol()`
// is refused where it is written.
declare const TypeId: unique symbol;

interface Branded {
  readonly [TypeId]?: number;
  readonly n: string;
}

declare const OtherId: unique symbol;

interface Other {
  readonly [OtherId]?: string;
  readonly m: number;
}

const b: Branded = { n: "x" };
const o: Other = { m: 2 };

console.log(b.n, o.m, JSON.stringify(b), JSON.stringify(o));
