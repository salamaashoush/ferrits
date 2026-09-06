// An arrow has no `arguments` of its own and reads the enclosing function's,
// so the array that function built rides in a slot after the receiver exactly
// as `this` does. `dual`'s `(self) => body(self, ...arguments)` is what wanted
// it, and the chain works one level at a time: an arrow inside an arrow
// captures from the one around it.
//
// `this` is the other half of the same shape. A function value here is a code
// pointer and an environment with no slot for a receiver, so `call` and
// `apply` drop the one they are given; that is the only position a `function`
// expression's own `this` may be written in, and every other reading of it is
// refused.

function tally(...xs: Array<unknown>): number {
  return xs.length;
}

const count = function (a: number, b: number): number {
  const inner = (): number => arguments.length;
  return inner();
};
console.log(count(7, 8));

const spread = function (a: string, b: string): number {
  const go = (): number => tally(...arguments);
  return go();
};
console.log(spread("x", "y"));

// Two levels of arrow between the reader and the function that built it.
const deep = function (a: number): number {
  const one = (): number => {
    const two = (): number => arguments.length;
    return two();
  };
  return one();
};
console.log(deep(1));

// An arrow that reads both the enclosing `arguments` and a capture of its own.
const both = function (a: number, b: number): string {
  const label = "n=";
  const go = (): string => label + arguments.length;
  return go();
};
console.log(both(3, 4));

// `this` handed to `apply` and to `call`, which drop it.
function add(a: number, b: number): number {
  return a + b;
}
const viaApply = function (this: unknown, a: number, b: number): number {
  return add.apply(this, [a, b]);
};
console.log(viaApply(1, 2));

const viaCall = function (this: unknown, a: number): number {
  return add.call(this, a, 10);
};
console.log(viaCall(5));

// The shape `dual` is written in, with both halves in one body.
type Dual = (a: number, b?: number) => number;
function dual2(body: (a: number, b: number) => number): Dual {
  return function (this: unknown, a: number, b?: number): number {
    if (arguments.length >= 2) {
      return body.apply(this, [a, b === undefined ? 0 : b]);
    }
    const later = (): number => tally(...arguments) * 1000;
    return later();
  };
}
const sum = dual2((x, y) => x + y);
console.log(sum(3, 4), sum(5));

// Called many times over, so the captured array is released many times.
let seen = 0;
for (let i = 0; i < 200; i++) {
  seen = seen + (i % 2 === 0 ? count(i, i) : deep(i));
}
console.log("seen:", seen);
