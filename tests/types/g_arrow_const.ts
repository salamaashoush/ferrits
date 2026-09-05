// A `const` bound to a generic arrow is a declaration, not a value: the callee
// is syntax the compiler can compile again once a call says what the type
// parameters are. That is the same monomorphisation `function f<A>` gets, and
// it is how a library writes a combinator. Before this the arrow was a closure
// with one entry and every `A` in its own signature read as an unknown type.
const identity = <A>(a: A): A => a;

const map = <A, B>(self: ReadonlyArray<A>, f: (a: A) => B): Array<B> => {
  const out: Array<B> = [];
  for (const x of self) out.push(f(x));
  return out;
};

const pair = <A, B>(a: A, b: B): { first: A; second: B } => ({
  first: a,
  second: b,
});

const twice = <A>(f: (a: A) => A, a: A): A => f(f(a));

console.log(identity(3) + 1, identity("s").toUpperCase(), identity(true));
console.log(map<string, number>(["a", "bb", "ccc"], (s) => s.length).join(","));
console.log(map<number, number>([1, 2, 3], (n) => n * 2).join(","));
const p = pair(identity(7), identity("seven"));
console.log(p.first, p.second);
console.log(twice((n: number) => n + 1, 5));
