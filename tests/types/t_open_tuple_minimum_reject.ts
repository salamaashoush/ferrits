// tsc-rejects: TS2322
// A homogeneous rest does not erase the required prefix length.
type AtLeastTwo = [number, number, ...number[]];
const short: AtLeastTwo = [1];
console.log(short.length);
