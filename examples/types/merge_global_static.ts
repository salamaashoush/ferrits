// tsllvm-refuses: `Date` is a type
//
// The static half of the same mechanism, and it is refused by a different
// message than the instance half and the global half, which is the sign that
// the three are one thing nobody has written rather than three gaps. Clean
// under `tsc` and prints `0` under node and bun.
declare global {
  interface DateConstructor {
    epoch(): number;
  }
}

Date.epoch = function () {
  return 0;
};

console.log(Date.epoch());

export {};
