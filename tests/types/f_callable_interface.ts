// An interface whose members are all call signatures is a function type rather
// than a layout, and that holds at every instantiation of a generic one.
//
// The declaration pass asks the question and skips a generic interface, having
// no arguments to resolve the signature in. Nothing asked it again where there
// were, so `Predicate<number>` reserved an empty layout and read as an
// `object#12` that nothing could call. Effect declares
// `interface Predicate<in A> { (a: A): boolean }` and every combinator in the
// module takes one.

interface Plain {
  (a: number): boolean;
}
const plain: Plain = (n) => n > 0;
console.log(plain(5), plain(-1));

interface Pred<A> {
  (a: A): boolean;
}
const num: Pred<number> = (n) => n > 0;
console.log(num(5), num(-1));

const str: Pred<string> = (s) => s.length > 2;
console.log(str("abc"), str("a"));

// A variance annotation, which is what Effect writes.
interface In<in A> {
  (a: A): boolean;
}
const inn: In<number> = (n) => n % 2 === 0;
console.log(inn(4), inn(5));

// Two arguments, and one used through another type.
interface Fold<A, B> {
  (acc: B, a: A): B;
}
const add: Fold<number, number> = (acc, n) => acc + n;
console.log([1, 2, 3].reduce<number>((a, b) => add(a, b), 0));

// Taken as a parameter and answered as a result, which is what a combinator
// over one does.
function negate<A>(p: Pred<A>): Pred<A> {
  return (a) => !p(a);
}
// The type argument is written out: reading `A` back off a `Pred<A>` argument
// is a separate question and is not this one.
const notPositive = negate<number>(num);
console.log(notPositive(5), notPositive(-1));

// The same instantiation twice is one type.
const again: Pred<number> = num;
console.log(again(7));

// An interface with a call signature *and* a property is not this: it is a
// layout with a callable in it, and stays refused.
