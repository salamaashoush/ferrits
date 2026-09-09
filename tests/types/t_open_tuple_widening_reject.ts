// tsc-rejects: TS2322
type AtLeastOne = [number, ...number[]];
type AtLeastTwo = [number, number, ...number[]];
const one: AtLeastOne = [1];
const two: AtLeastTwo = one;
console.log(two.length);
