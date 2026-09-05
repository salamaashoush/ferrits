// The rest of what an arrow may be written as, each monomorphised the way the
// `function` form is: a constraint, a default, a rest parameter, a body in
// braces, a class held over the parameter, and one generic arrow calling
// another.
class Box<T> {
  constructor(readonly value: T) {}
}

const boxed = <A>(a: A): Box<A> => new Box(a);

const constrained = <A extends { length: number }>(a: A): number => a.length;

const withDefault = <A>(a: A, n = 2): string => `${a}:${n}`;

const wrap = <A>(a: A): string => `<${a}>`;

const both = <A, B>(a: A, b: B): string => `${wrap(a)}|${wrap(b)}`;

const block = <A>(a: A): string => {
  const seen: Array<string> = [];
  seen.push(wrap(a));
  return seen.join("");
};

console.log(boxed(41).value + 1, boxed("hi").value.toUpperCase());
console.log(constrained("hello"), constrained([1, 2, 3]));
console.log(withDefault(1), withDefault("a", 9));
console.log(both(1, "two"));
console.log(block(7), block("q"));
