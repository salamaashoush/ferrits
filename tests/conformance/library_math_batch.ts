import { strictEqual } from "node:assert";
import { Matrix, Vector3 } from "../../lib/@ferrits/math/linear.ts";
import { normalizeVectors3, transformDirections3, transformPoints3 } from "../../lib/@ferrits/math/batch.ts";

function expectRangeError(action: () => void): void {
  let caught = false;
  try { action(); } catch (error) {
    strictEqual(error instanceof RangeError, true);
    caught = true;
  }
  strictEqual(caught, true);
}

const matrix = new Matrix(2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 0, 0, 0, 1);
const input = new Float64Array([1, 2, 3, -2, 4, -7, 0, 0, 0]);
const output = new Float64Array(input.length + 1);
output[input.length] = 123;
transformPoints3(output, input, matrix);
for (let i = 0; i < input.length; i += 3) {
  const expected = new Vector3(input[i]!, input[i + 1]!, input[i + 2]!).transform(matrix);
  strictEqual(output[i], expected.x);
  strictEqual(output[i + 1], expected.y);
  strictEqual(output[i + 2], expected.z);
}
strictEqual(output[input.length], 123);
const inplace = input.slice();
transformPoints3(inplace, inplace, matrix);
for (let i = 0; i < input.length; i++) strictEqual(inplace[i], output[i]);
const narrow = new Float32Array(input);
const mixed = new Float64Array(input.length);
transformPoints3(mixed, narrow, matrix);
for (let i = 0; i < input.length; i++) strictEqual(mixed[i], output[i]);
transformDirections3(narrow, input, Matrix.translate(new Vector3(7, 11, 13)));
for (let i = 0; i < input.length; i++) strictEqual(narrow[i], input[i]);
const vectors = new Float64Array([3, 4, 0, 0, 0, 0, 1e300, 0, 0, 1e-300, 0, 0]);
normalizeVectors3(vectors, vectors);
const expected = new Float64Array([0.6, 0.8, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0]);
for (let i = 0; i < vectors.length; i++) strictEqual(vectors[i], expected[i]);
const shared = new Float64Array(12);
expectRangeError(() => transformPoints3(shared.subarray(1, 10), shared.subarray(0, 9), matrix));
expectRangeError(() => transformPoints3(new Float64Array(2), input, matrix));
expectRangeError(() => normalizeVectors3(output, new Float64Array(2)));
transformDirections3(shared.subarray(6, 12), shared.subarray(0, 6), matrix);
transformPoints3(new Float32Array(), new Float64Array(), matrix);
const extremes = new Float64Array([
  Number.MAX_VALUE, Number.MAX_VALUE, 0,
  Number.MIN_VALUE, Number.MIN_VALUE, 0,
  -Number.MAX_VALUE, 0, Number.MAX_VALUE,
  -Number.MIN_VALUE, 0, Number.MIN_VALUE,
  0, -0, Number.MIN_VALUE,
]);
const extremeOutput = new Float64Array(extremes.length);
normalizeVectors3(extremeOutput, extremes);
for (let i = 0; i < extremes.length; i += 3) {
  strictEqual(Math.abs(Math.hypot(extremeOutput[i]!, extremeOutput[i + 1]!, extremeOutput[i + 2]!) - 1) < 1e-15, true);
  const expectedVector = new Vector3(extremes[i]!, extremes[i + 1]!, extremes[i + 2]!).normalize();
  strictEqual(extremeOutput[i], expectedVector.x);
  strictEqual(extremeOutput[i + 1], expectedVector.y);
  strictEqual(extremeOutput[i + 2], expectedVector.z);
}
strictEqual(Object.is(extremeOutput[13], -0), true);
const nonfinite = new Float64Array([Infinity, NaN, -2, NaN, 1, 2, -Infinity, -0, 3]);
normalizeVectors3(nonfinite, nonfinite);
strictEqual(Number.isNaN(nonfinite[0]!), true);
strictEqual(Number.isNaN(nonfinite[1]!), true);
strictEqual(Object.is(nonfinite[2], -0), true);
strictEqual(Number.isNaN(nonfinite[3]!), true);
strictEqual(Number.isNaN(nonfinite[4]!), true);
strictEqual(Number.isNaN(nonfinite[5]!), true);
strictEqual(Number.isNaN(nonfinite[6]!), true);
strictEqual(Object.is(nonfinite[7], -0), true);
strictEqual(nonfinite[8], 0);
console.log("math batch vectors passed");
