// tsllvm-refuses: `makeClass` instantiates itself without end
//
// A generic function whose class hands itself back to the same function is
// one instance per class, each class extending the one before, and nothing in
// the types ever stops it. Effect's `Schema.Class` is this shape. It is
// refused once the chain is sixteen instances deep, where it used to run to a
// count over every instance in the program and carry every ancestor's fields
// in each class on the way: twelve million of them and ten gigabytes to check
// Effect.
function makeClass<Inherited extends new (...args: any[]) => any>(
  Inherited: Inherited,
  tag: string,
) {
  const out = class extends Inherited {
    static readonly tag = tag;
    static extend(next: string) {
      return makeClass(this, next);
    }
  };
  return out;
}

class Root {}
const A = makeClass(Root, "a");
const B = A.extend("b");
console.log(B.tag);
