// tsllvm-refuses: reading a class's statics through a function type is not built yet
// A class value where a construct signature with properties is wanted. The
// statics are the class's own variables and the closure carries none of them,
// so `c.count` read `undefined` where node reads 3: a wrong answer, refused
// until a class value carries its statics.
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
