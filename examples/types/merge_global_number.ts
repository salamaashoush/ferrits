// A receiver that is a number, which is the one type with two representations
// here. It crosses this boundary as a double both ways, the way a closure's
// arguments already do: `this` is not a parameter of the declaration, so there
// is nowhere in the signature for a receiver's representation to be recorded
// and nothing for the fixpoint to settle. Without that, 21 arrived as an
// `i64` read as a `double`.
declare global {
  interface Number {
    twice(): number;
  }
  interface Array<T> {
    tally(): number;
  }
}

Number.prototype.twice = function () {
  // `this.valueOf()` rather than `this`: `tsc` types `this` on `Number` as the
  // wrapper object, and this compiler has no wrapper type so it is the
  // primitive. Writing what `tsc` wants keeps the probe a program both accept.
  return this.valueOf() * 2;
};

Array.prototype.tally = function () {
  let n = 0;
  for (const _ of this) n++;
  return n;
};

const n = 21;
let m = 5;
console.log(n.twice(), (21).twice(), m.twice());
console.log([10, 20, 30].tally(), ([] as number[]).tally());

export {};
