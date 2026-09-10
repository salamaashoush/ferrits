type Equivalence<in A> = (self: A, that: A) => boolean;
const make = <A>(equivalent: (self: A, that: A) => boolean): Equivalence<A> =>
  (self: A, that: A): boolean => self === that || equivalent(self, that);

const numbers: Equivalence<number> = make((self, that) => globalThis.Number.isNaN(self) && globalThis.Number.isNaN(that));
console.log(numbers(NaN, NaN), numbers(1, 2), numbers(1.75, 1.75));

function negate<A>(equivalent: Equivalence<A>): Equivalence<A> {
  return (self: A, that: A): boolean => !equivalent(self, that);
}
const different = negate((self: string, that: string): boolean => self.toLowerCase() === that.toLowerCase());
console.log(different("Salama", "salama"), different("one", "two"));

type Comparison<T> = Equivalence<T>;
function wrap<A>(equivalent: Equivalence<A>): Comparison<A> { return equivalent; }
const words: Comparison<string> = wrap((self, that) => self.toLowerCase() === that.toLowerCase());
console.log(words("Value", "value"), words("one", "two"));

interface Comparable<T> { (self: T, that: T): boolean }
function fromInterface<A>(equivalent: Comparable<A>): Equivalence<A> { return equivalent; }
const existing: Comparable<number> = (self, that) => self === that;
console.log(fromInterface(existing)(1.25, 1.25));
