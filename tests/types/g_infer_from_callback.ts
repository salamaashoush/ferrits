// A type parameter a call can only read off an unannotated callback's body.
// `map(xs, (a) => a.length)` settles `A` from `xs` and only then knows what to
// type the lambda at, which is the second pass tsc makes over a
// context-sensitive argument. The hint was refused for any mention of a type
// parameter at all, settled or not, so every combinator written this way read
// "cannot tell what `B` is" and that is the shape a library's `map` has.
function mapFn<A, B>(self: ReadonlyArray<A>, f: (a: A) => B): Array<B> {
  const out: Array<B> = [];
  for (const x of self) out.push(f(x));
  return out;
}

const mapArrow = <A, B>(self: ReadonlyArray<A>, f: (a: A) => B): Array<B> =>
  mapFn(self, f);

console.log(mapFn(["a", "bb", "ccc"], (s) => s.length).join(","));
console.log(mapFn([1, 2, 3], (n) => `${n}!`).join(","));
console.log(mapArrow([1, 2, 3], (n) => n * 2).join(","));
console.log(mapArrow(["x", "y"], (s) => s === "x").join(","));
