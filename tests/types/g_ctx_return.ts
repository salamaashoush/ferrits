// What the position a call sits in says about a type parameter no argument
// mentions. `none()` takes nothing at all, so the only thing that can settle
// `A` is the type the result is wanted at; without reading it the declared
// default stands, and the `Option<never>` that makes is a second union with a
// layout of its own. That was `expected `None | Some`, found `None | Some |
// None | Some``, the two instantiations of one alias joined rather than
// collapsed.
//
// Read after the arguments and before the default, which is the order
// TypeScript infers in.

interface None<out A> {
  readonly _tag: "None";
}
interface Some<out A> {
  readonly _tag: "Some";
  readonly value: A;
}
type Option<A> = None<A> | Some<A>;

function none<A = never>(): Option<A> {
  return { _tag: "None" };
}
function some<A>(value: A): Option<A> {
  return { _tag: "Some", value };
}

// Both arms answer the same union, so the ternary is that union and not four
// members of two.
function divide(self: number, that: number): Option<number> {
  return that === 0 ? none() : some(self / that);
}

function show(o: Option<number>): string {
  return o._tag === "Some" ? `some(${o.value})` : "none";
}

console.log(show(divide(6, 3)));
console.log(show(divide(6, 0)));

// The alias is a rewrite with no layout of its own, so the arguments are read
// by unifying what it rewrites to. Written out as the union it stands for, it
// is the same answer.
function nothing<A = never>(): None<A> | Some<A> {
  return { _tag: "None" };
}
function orNothing(b: boolean): Option<string> {
  return b ? some("x") : nothing();
}
function show2(o: Option<string>): string {
  return o._tag === "Some" ? o.value : "-";
}
console.log(show2(orNothing(true)), show2(orNothing(false)));

// An argument still wins over the position: `A` is what was passed, and the
// annotation is what it has to fit rather than what it is read from.
function first<A>(xs: ReadonlyArray<A>): Option<A> {
  return xs.length === 0 ? none() : some(xs[0] as A);
}
console.log(show(first([4, 5])), show(first<number>([])));
