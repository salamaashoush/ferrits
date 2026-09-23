// A property narrowed through a base a test narrowed first: `x.count` after
// `typeof x === "number"` ruled the number out is the options' field, and an
// `=== undefined` test on it narrows it like any other path.
interface Opts {
  count?: number;
  name: string;
}

function f(x: Opts | number): number {
  if (typeof x === "number") return x;
  return x.count === undefined ? 1 : x.count + 1;
}

function g(x: Opts): number {
  return x.count === undefined ? 1 : x.count + 1;
}

console.log(f(3), f({ name: "a" }), f({ count: 5, name: "b" }), g({ name: "c", count: 2 }));
