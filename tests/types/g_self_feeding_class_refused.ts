// A generic function whose class hands itself back to the same function
// (Effect's `Schema.Class` `.extend(...)` shape) collapses polymorphic
// recursion of local classes to a fixed point so `B.tag` runs and prints "b",
// matching node.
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
