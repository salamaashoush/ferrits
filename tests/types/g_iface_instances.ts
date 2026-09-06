// Two instantiations of one interface are two layouts. `instantiate` reserves
// one per set of arguments rather than interning it, so `Iter<A>` and `Iter<B>`
// are two indices carrying one name, and the pair has to be read field by
// field the way two object types already are.
//
// An interface reached the witness coercion instead, which asks whether the
// value has the *methods* the type names and answers no at the first data
// field it meets. Every `Effect` carrying an iterator therefore disagreed with
// every other about it: 235 sites, the largest single field disagreement in
// the library, and `Iter` below is that shape with the data field in it.

interface Iter<T> {
  readonly done: boolean;
  next(): T;
}

interface Holder<out A> {
  readonly a: A;
  readonly steps: Iter<A>;
}

function iterOf<T>(v: T): Iter<T> {
  return { done: false, next: () => v };
}

function hold<A>(a: A): Holder<A> {
  return { a, steps: iterOf(a) };
}

// The member is read back through a second instantiation of `Iter`, which is
// the comparison the witness could not make.
function readBack<A>(h: Holder<A>): A {
  return h.steps.next();
}

console.log(readBack(hold(41)) + 1);
console.log(readBack(hold("s")).length);

// `never` shares every slot, because nothing is ever in one to release. A
// covariant position holding the bottom goes anywhere the position admits, and
// `tsc` takes it. Nothing ever produces one, which is the whole point, so the
// value here is a function that does not return.
function noHolder(): Holder<never> {
  throw new Error("a `Holder<never>` has no values");
}

// The type parameter case, which is the one the library writes: `A` is a
// stand-in and the bottom still goes into it.
function widen<A>(): Holder<A> {
  return noHolder();
}

// The concrete form of the same thing, which already worked and is here so the
// pair cannot drift apart.
function asNumber(): Holder<number> {
  return noHolder();
}

console.log(typeof widen, typeof asNumber);

// And it really is unreachable, which is what makes the two sound.
try {
  noHolder();
} catch (e) {
  console.log(e instanceof Error ? e.message : "?");
}
