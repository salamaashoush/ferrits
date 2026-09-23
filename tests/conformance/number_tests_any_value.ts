// `Number.isNaN` and its three siblings take anything, which is how
// TypeScript declares them: a value that is not a number answers false, and an
// absent one is not a number. Decided by the argument's type where it is
// written, so a `number | undefined` tests its presence first.
const values: (number | undefined)[] = [1, NaN, undefined, Infinity, 2.5, 9007199254740992];
for (const v of values) {
  console.log(v, Number.isNaN(v), Number.isFinite(v), Number.isInteger(v), Number.isSafeInteger(v));
}
const arr = new Float32Array([NaN, 3]);
console.log(Number.isNaN(arr[0]), Number.isNaN(arr[1]), Number.isNaN(arr[5]));
console.log(Number.isNaN("NaN"), Number.isFinite("1"), Number.isInteger(true), Number.isNaN(null));
const n: number | null = null;
console.log(Number.isNaN(n), Number.isFinite(n));
