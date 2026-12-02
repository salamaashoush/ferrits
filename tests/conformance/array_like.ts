function sumArrayLike(xs: ArrayLike<number>): number {
  let total = 0;
  for (let i = 0; i < xs.length; i++) {
    total += xs[i] ?? 0;
  }
  return total;
}

function bumpPair(xs: number[] | Float32Array | Int32Array, idx: number): number {
  xs[idx] = (xs[idx] ?? 0) + 10;
  xs[idx]++;
  return xs[idx] ?? -1;
}

function joinStrings(xs: ArrayLike<string>): string {
  let out = "";
  for (let i = 0; i < xs.length; i++) {
    if (i > 0) out += ",";
    out += xs[i] ?? "";
  }
  return out;
}

const arr = [1, 2, 3, 4];
const f32 = new Float32Array([1.5, 2.5, 3.0]);
const i32 = new Int32Array([10, 20, 30]);
const u8 = new Uint8Array([5, 15, 25]);
const u16 = new Uint16Array([100, 200]);

console.log(sumArrayLike(arr));
console.log(sumArrayLike(f32));
console.log(sumArrayLike(i32));
console.log(sumArrayLike(u8));
console.log(sumArrayLike(u16));
console.log(bumpPair(arr, 1), arr[1]);
console.log(bumpPair(f32, 0), f32[0]);
console.log(bumpPair(i32, 2), i32[2]);
console.log(joinStrings(["alpha", "beta", "gamma"]));
