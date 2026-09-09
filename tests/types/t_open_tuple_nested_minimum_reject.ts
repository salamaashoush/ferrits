// tsc-rejects: TS2322
type Two = [number, number, ...number[]];
type Copy = [...Two];
const bad: Copy = [1];
console.log(bad.length);
