// A generic arrow that is not a declaration: it is one closure with one entry,
// so its own type parameters take the widest the declaration admits, which is
// what a signature written as a type already does. Without a scope to bind
// them in, every `<A>` a lambda declared for itself read as an unknown type,
// and `dual(2, <A, B>(self, f) => ...)` is how a library writes the
// implementation half of a dual signature.
function dual<F>(arity: number, f: F): F {
  void arity;
  return f;
}

const widened = dual(2, <A>(a: A): string => `${a}`);
const constrained = dual(1, <A extends string>(a: A): string => a);

const held: { readonly run: <A>(a: A) => string } = {
  run: <A>(a: A): string => `${a}`,
};

console.log(widened("x"), widened(1));
console.log(constrained("y"));
console.log(held.run(2));
