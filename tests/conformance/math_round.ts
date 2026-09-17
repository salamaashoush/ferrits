const view = new DataView(new ArrayBuffer(8));
let hashLow = 0, hashHigh = 0, count = 0;

function check(low: number, high: number): void {
  view.setUint32(0, low, true);
  view.setUint32(4, high, true);
  const value = Math.round(view.getFloat64(0, true));
  view.setFloat64(0, Number.isNaN(value) ? Number.NaN : value, true);
  hashLow = Math.imul(hashLow ^ view.getUint32(0, true), 16777619) >>> 0;
  hashHigh = Math.imul(hashHigh ^ view.getUint32(4, true), 16777619) >>> 0;
  count++;
}

const fractions = [0, 1, 0x3ffff, 0x40000, 0x7ffff, 0x80000, 0xbffff, 0xc0000, 0xfffff];
const tails = [0, 1, 0xfffffffe, 0xffffffff];
for (let sign = 0; sign < 2; sign++) {
  for (let exponent = 0; exponent < 2048; exponent++) {
    for (const fraction of fractions) {
      for (const tail of tails) check(tail, (sign << 31) | (exponent << 20) | fraction);
    }
  }
}
console.log("boundaries", count, hashLow, hashHigh);

let state = 4;
function next(): number {
  state ^= state << 13;
  state ^= state >>> 17;
  state ^= state << 5;
  return state >>> 0;
}
for (let i = 0; i < 32768; i++) check(next(), next());
console.log("random", count, hashLow, hashHigh);

const halves = [-4503599627370495.5, -2.5, -1.5, -0.5, -0, 0,
  0.5, 1.5, 2.5, 4503599627370495.5];
for (const value of halves) console.log(value, Math.round(value), 1 / Math.round(value));
