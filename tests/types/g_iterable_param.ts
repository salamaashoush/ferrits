// `Iterable<T>` resolves to one shape, a generator, so a parameter declared
// that way took a generator and refused the array, set, string and map that
// are every other thing `for...of` walks. The callee is specialised on what it
// was handed instead, which is the answer a whole-program compiler has and the
// same one a structural parameter already gets: a body reaching for something
// only a generator has is then a refusal in that body.
//
// The inference half goes with it. `take(xs: Iterable<A>)` handed an array had
// nothing to read `A` off and said it could not tell, and that is the shape a
// library's whole collection surface is written in.
function total(c: Iterable<number>): number {
  let t = 0;
  for (const x of c) t += x;
  return t;
}

const fromIterable = <A>(c: Iterable<A>): Array<A> =>
  Array.isArray(c) ? c : Array.from(c);

const take = <A>(self: Iterable<A>, n: number): Array<A> => {
  const input = fromIterable(self);
  return input.slice(0, n);
};

function* threeTimes(n: number): Generator<number> {
  yield n;
  yield n;
  yield n;
}

console.log(total([1, 2, 3]), total(new Set([4, 5])), total(threeTimes(7)));
console.log(take([1, 2, 3], 2).join(","));
console.log(take(["a", "b", "c"], 2).join(","));
console.log(take(new Set([9, 8]), 1).join(","));
