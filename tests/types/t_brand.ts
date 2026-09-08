// `new (_: never): T` is a construct signature nothing can invoke, no value of
// `never` existing, and TypeScript uses it as a brand: a plain object is not
// assignable to a type carrying one, which `t_brand_literal_reject.ts` and
// `t_brand_assign_reject.ts` pin, and `as` is the one way to make one. Here
// the brand is a mark on the layout and part of its interning key, so a
// branded value has the fields it has, is released the way they are, and pays
// nothing at run time for the mark.
interface Brand<T> { new (_: never): T }
interface Point { x: number; y: number }
type Tagged = Brand<{ v: string }> & Point;

function tag(p: Point): Tagged { return p as Tagged; }
function untag(t: Tagged): Point { return t; }
function sum(t: Tagged): number { return t.x + t.y; }

const t = tag({ x: 1, y: 2 });
const back = untag(t);
console.log(sum(t), back.x, back.y, t === back);

// A brand inherited: an interface extending a branded one carries it, and a
// value of the derived goes where the base is wanted.
interface Base { new (_: never): {}; readonly kind: string }
interface Derived extends Base { readonly size: number }
const d = { kind: "box", size: 3 } as Derived;
const b: Base = d;
console.log(b.kind, d.size, [d, d].map((v) => v.size).join(","));
