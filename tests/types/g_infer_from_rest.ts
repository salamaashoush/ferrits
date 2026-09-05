// A type parameter that appears only in a rest parameter's element type. The
// walk read `items` alone, and the rest is not one of them, so every variadic
// generic read "cannot tell what `A` is". The first element decides, so a call
// mixing two types is refused here rather than widened to the union tsc infers.
function countFn<A>(...xs: Array<A>): number {
  return xs.length;
}

const joinArrow = <A>(sep: string, ...xs: Array<A>): string => xs.join(sep);

console.log(countFn(1, 2, 3), countFn("a", "b"));
console.log(joinArrow("-", 1, 2, 3));
console.log(joinArrow("+", "a", "b"));
