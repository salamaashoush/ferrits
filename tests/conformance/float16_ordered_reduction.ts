function sum(values: Float16Array): number {
  let result = 0;
  for (let i = 0; i < values.length; i++) result += values[i] as number;
  return result;
}

const buffer = new ArrayBuffer(65536 * 2);
const bits = new Uint16Array(buffer);
const values = new Float16Array(buffer);
const view = new DataView(buffer);
for (let i = 0; i < bits.length; i++) bits[i] = i;

let mismatches = 0;
for (let i = 0; i < values.length; i++) {
  const expected = view.getFloat16(i * 2, true);
  if (!Object.is(values[i], expected)) mismatches++;
}
if (mismatches !== 0) throw new Error(`Float16 widening mismatches: ${mismatches}`);
console.log("widened", values.length);

let reductions = 0;
for (let start = 0; start < values.length; start += 127) {
  const end = Math.min(start + 127, values.length);
  let expected = 0;
  for (let i = start; i < end; i++) expected += view.getFloat16(i * 2, true);
  if (!Object.is(sum(values.subarray(start, end)), expected)) {
    throw new Error(`Float16 reduction mismatch: ${start}`);
  }
  reductions++;
}
console.log("reductions", reductions);
console.log("zeros", Object.is(values[0], 0), Object.is(values[32768], -0));
