// A class value where a construct signature with properties is wanted.
// Coercing the class constructor copies its static fields onto the function
// value so `c.count` reads 3, matching node.
interface Ctor {
  new (): object;
  count?: number;
}
class P {
  static count = 3;
}
function read(c: Ctor): number {
  return c.count ?? -1;
}
console.log(read(P));
