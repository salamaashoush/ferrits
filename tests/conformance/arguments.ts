// `arguments`, which is the arguments a call actually passed.
//
// There is nothing dynamic in it here. The arity is the signature's and the
// count is the word every closure entry already carries, so what a body pays
// is one array and one branch per parameter, and only where its own source
// names the word. `dual` in Effect is what wanted it: the function it returns
// reads `arguments.length` to tell `map(xs, f)` from `map(f)`.

const count = function (a: number, b?: number): string {
  return arguments.length + "/" + a + "/" + (b === undefined ? "-" : b);
};
console.log(count(1));
console.log(count(1, 2));

// A default is applied by the same count, so the two agree about what
// arrived.
const withDefault = function (a: string, b: string = "D"): string {
  return arguments.length + ":" + a + b;
};
console.log(withDefault("x"));
console.log(withDefault("x", "y"));

// An element, which is `unknown` and has to be tested before it is used.
const first = function (a: string, b: string): string {
  const v = arguments[0];
  return typeof v === "string" ? v.toUpperCase() : "?";
};
console.log(first("hi", "there"));

// A spread of it, which walks the same payload an array's does.
function tally(...xs: Array<unknown>): number {
  return xs.length;
}
const spread = function (a: number, b: number): number {
  return tally(...arguments);
};
console.log(spread(1, 2));

// The shape `dual` is: a returned function that tells its two call forms apart
// by how many arguments arrived.
type Dual = (a: number, b?: number) => number;
function dual2(body: (a: number, b: number) => number): Dual {
  return function (a: number, b?: number): number {
    if (arguments.length >= 2) {
      return body(a, b === undefined ? 0 : b);
    }
    return a * 1000;
  };
}
const add = dual2((x, y) => x + y);
console.log(add(3, 4), add(5));

// A body that never names it pays nothing, which is every other function here;
// this one is the witness that they still work beside it.
const plain = function (a: number, b: number): number {
  return a + b;
};
console.log(plain(2, 3));

// Called many times over, so the array is built and released many times.
let seen = 0;
for (let i = 0; i < 300; i++) {
  seen = seen + (i % 2 === 0 ? count(i) : count(i, i)).length;
}
console.log("seen:", seen);
