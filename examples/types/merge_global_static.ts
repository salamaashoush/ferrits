// The static half of the same mechanism, which `lib.d.ts` spells
// `XConstructor`. No receiver, so the body takes none and `this` inside it is
// what `this` in any other function here is.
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
