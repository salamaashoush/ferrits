// A function type that declares `this` is an entry taking a receiver, so a
// function written with one is called on the object the slot was read from.
interface Counter {
  n: number;
  bump(by: number): number;
}

const bump = function (this: Counter, by: number): number {
  this.n += by;
  return this.n;
};

type Held = { n: number; bump: (this: Counter, by: number) => number };
const held: Held = { n: 10, bump };
console.log(held.bump(1), held.n);

class Annotated implements Counter {
  n = 1;
  bump: (this: Counter, by: number) => number = bump;
}
const annotated = new Annotated();
console.log(annotated.bump(2), annotated.bump(3), annotated.n);

class Inferred {
  n = 1;
  bump = bump;
}
const inferred = new Inferred();
console.log(inferred.bump(2), inferred.bump(3), inferred.n);

const plain: Counter = { n: 100, bump };
console.log(plain.bump(1), plain.n);

function each(list: Held[], by: number): number[] {
  return list.map((one) => one.bump(by));
}
console.log(each([held, { n: 0, bump }], 5));
