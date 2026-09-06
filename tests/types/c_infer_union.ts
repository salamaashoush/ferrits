// A conditional's pattern is matched rather than resolved, and the walk that
// matches it is shallow: a shape it has no arm for answers no and the false
// arm is taken. What it must never do is resolve the pattern, because
// resolving an `infer` reports that the `infer` is outside the subset, which
// is a message about a position the program wrote correctly.
//
// So `has_infer` has to be complete over the shapes an `infer` can stand in,
// and not merely over the ones the match knows.

interface Box<A> {
  readonly v: A;
}

// A union in the pattern: members are read in the order they were written and
// the first that matches is the answer.
type Held<T> = T extends Box<infer A> | number ? A : never;

// The same with the wildcard member Effect writes, which matches anything and
// so has to come second to mean what it says.
type HeldOr<T> = T extends Box<infer A> | infer _ ? A : never;

// `readonly` is a promise about writing; the tuple underneath is what has the
// elements.
type Both<T> = T extends readonly [infer A, infer B] ? [A, B] : never;

function held(b: Box<number>): Held<Box<number>> {
  return b.v;
}
function heldOr(b: Box<string>): HeldOr<Box<string>> {
  return b.v;
}
function both(p: readonly [number, string]): Both<readonly [number, string]> {
  return [p[0], p[1]];
}

console.log(held({ v: 41 }) + 1);
console.log(heldOr({ v: "x" }).length);
const [n, s] = both([7, "seven"] as const);
console.log(n, s);

// The arms that do match still match, which is what says the completeness
// above cost nothing.
type Elem<T> = T extends ReadonlyArray<infer A> ? A : never;
type Ret<T> = T extends (...args: never[]) => infer R ? R : never;

function first(xs: ReadonlyArray<number>): Elem<ReadonlyArray<number>> {
  return xs[0] as number;
}
function ran(f: () => string): Ret<() => string> {
  return f();
}
console.log(first([3, 4]), ran(() => "ran"));

// A name the matching member never reached is `unknown`, which is what `tsc`
// gives an `infer` nothing inferred. The wildcard member below is what matches
// a `number`, so `A` is bound by nothing and the true arm still has to answer.
// Reading it as undeclared was 7 of Effect's declaration sites, `EffectUnify`
// being written exactly this way.
type HeldOrUnknown<T> = T extends Box<infer A> | infer _ ? A : never;

function widened(x: HeldOrUnknown<number>): string {
  return typeof x;
}
console.log(widened(1 as unknown));
console.log(heldOr({ v: "y" }));
