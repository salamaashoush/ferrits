// tsllvm-refuses: a field needs a type annotation
//
// The other half of `x_field_arrow.ts`. A generic arrow has a type parameter
// with no scope here to be bound in, and a rest parameter is not packed at a
// call through a class field, so reading either would answer a type the
// builder cannot serve. Both stay what the field message already said.

class Store {
  wrap = <T>(v: T): T[] => [v];
}

console.log(new Store().wrap(1));
