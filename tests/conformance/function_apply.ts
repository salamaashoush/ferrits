// `f.call(this, a, b)` and `f.apply(this, args)`, written out at the call.
//
// Neither is dynamic. The receiver is a closure whose type declares how many
// parameters it takes, so the call is the one the program could have written
// directly, and what separates the two is only where the arguments come from:
// one written out, one read out of an array by index at that same arity.
//
// The `this` goes nowhere. A function value here is a code pointer and an
// environment with no slot to rebind, so one other than the receiver already
// has is refused rather than dropped quietly.

function add(a: number, b: number): number {
  return a + b;
}

const f = add;
console.log(f.call(undefined, 1, 2));
console.log(f.apply(undefined, [3, 4]));

const join = function (a: string, b: string): string {
  return a + "|" + b;
};
console.log(join.call(null, "x", "y"));
console.log(join.apply(null, ["p", "q"]));

// An array shorter than the arity leaves the rest `undefined`, which for a
// parameter that admits one is what JavaScript passes.
const maybe = function (a: string, b?: string): string {
  return a + "/" + (b === undefined ? "-" : b);
};
console.log(maybe.apply(undefined, ["one"]));
console.log(maybe.apply(undefined, ["one", "two"]));

// A rest signature takes one argument and it is the array, so `apply` hands
// over the one it was given and `call` packs what was written.
function tally(...xs: Array<string>): number {
  return xs.length;
}
const t = tally;
console.log(t.apply(undefined, ["a", "b", "c"]));
console.log(t.call(undefined, "x", "y"));

// `arguments` through `apply` is what `dual` writes, and `tsc` takes it only
// behind the `as any` it puts there: `CallableFunction.apply` wants the
// parameter tuple and an `IArguments` is not one. What this compiler needs of
// it is that the array hold what the rest holds, which is the case below.

const wide: Function = (a: number, b: number) => a * b;
const packed: Array<unknown> = [3, 4];
console.log(wide.apply(undefined, packed));
console.log(wide.call(undefined, 5, 6));

// Called in a loop, so the array the call builds is released many times over.
let acc = 0;
for (let i = 0; i < 200; i++) {
  const r = f.apply(undefined, [i, 1]);
  acc = acc + r;
}
console.log("acc:", acc);
