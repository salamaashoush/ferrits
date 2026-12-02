type PixelArray = Uint8ClampedArray | Float16Array;

function sumFirstFour(arr: PixelArray): number {
  let s = 0;
  for (let i = 0; i < 4; i++) {
    s += arr[i]!;
  }
  return s;
}

function bumpAt(arr: PixelArray, idx: number, delta: number): number {
  arr[idx] += delta;
  return arr[idx]!;
}

function getIdx(base: number): number {
  return base + 1;
}

const u8: PixelArray = new Uint8ClampedArray([10, 20, 30, 40]);
const f16: PixelArray = new Float16Array([0.5, 1.5, 2.0, 4.0]);

// Direct reads + dynamic call index
console.log("u8-sum", sumFirstFour(u8), u8[getIdx(0)]);
console.log("f16-sum", sumFirstFour(f16), f16[getIdx(1)]);

// Direct writes (including clamping on Uint8ClampedArray and float16 on Float16Array)
u8[0] = 300;
u8[1] = -5;
f16[0] = 1.25;
f16[3] = 0.75;
console.log("u8-after", u8[0], u8[1], u8[2], u8[3]);
console.log("f16-after", f16[0], f16[1], f16[2], f16[3]);

// Compound assign and update operators
console.log("u8-bump", bumpAt(u8, 2, 15));
console.log("f16-bump", bumpAt(f16, 1, 0.5));
const pre = ++u8[3];
const post = f16[2]++;
console.log("inc", pre, u8[3], post, f16[2]);

// Out-of-bounds read/write matches JS semantics (undefined read, silent no-op write)
u8[99] = 42;
f16[99] = 42;
console.log("oob", u8[99], f16[99], u8.length, f16.length);
