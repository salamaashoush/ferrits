import { Matrix, Vector3 } from "./linear.ts";

export type FloatBuffer = Float32Array | Float64Array;

function outputRange<O extends FloatBuffer, I extends FloatBuffer>(out: O, input: I): void {
  if (input.length % 3 !== 0 || out.length < input.length) {
    throw new RangeError("expected complete three-component vectors and sufficient output space");
  }
  if ((out as FloatBuffer) === (input as FloatBuffer) || out.buffer !== input.buffer || input.length === 0) return;
  const end = out.byteOffset + input.length * out.BYTES_PER_ELEMENT;
  if (out.byteOffset < input.byteOffset + input.byteLength && input.byteOffset < end) {
    throw new RangeError("overlapping vector views must use the same input and output view");
  }
}

export function transformPoints3<O extends FloatBuffer, I extends FloatBuffer>(out: O, input: I, matrix: Matrix): void {
  outputRange(out, input);
  const m0 = matrix.m0, m1 = matrix.m1, m2 = matrix.m2;
  const m4 = matrix.m4, m5 = matrix.m5, m6 = matrix.m6;
  const m8 = matrix.m8, m9 = matrix.m9, m10 = matrix.m10;
  const m12 = matrix.m12, m13 = matrix.m13, m14 = matrix.m14;
  for (let i = 0; i < input.length; i += 3) {
    const x = input[i]!, y = input[i + 1]!, z = input[i + 2]!;
    out[i] = m0 * x + m4 * y + m8 * z + m12;
    out[i + 1] = m1 * x + m5 * y + m9 * z + m13;
    out[i + 2] = m2 * x + m6 * y + m10 * z + m14;
  }
}

export function transformDirections3<O extends FloatBuffer, I extends FloatBuffer>(out: O, input: I, matrix: Matrix): void {
  outputRange(out, input);
  const m0 = matrix.m0, m1 = matrix.m1, m2 = matrix.m2;
  const m4 = matrix.m4, m5 = matrix.m5, m6 = matrix.m6;
  const m8 = matrix.m8, m9 = matrix.m9, m10 = matrix.m10;
  for (let i = 0; i < input.length; i += 3) {
    const x = input[i]!, y = input[i + 1]!, z = input[i + 2]!;
    out[i] = m0 * x + m4 * y + m8 * z;
    out[i + 1] = m1 * x + m5 * y + m9 * z;
    out[i + 2] = m2 * x + m6 * y + m10 * z;
  }
}

export function normalizeVectors3<O extends FloatBuffer, I extends FloatBuffer>(out: O, input: I): void {
  outputRange(out, input);
  for (let i = 0; i < input.length; i += 3) {
    const x = input[i]!, y = input[i + 1]!, z = input[i + 2]!;
    if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) {
      // Math.hypot gives infinity precedence over NaN, unlike a sum of squares.
      const length = Math.hypot(x, y, z);
      out[i] = x / length;
      out[i + 1] = y / length;
      out[i + 2] = z / length;
    } else {
      const normalized = new Vector3(x, y, z).normalize();
      out[i] = normalized.x;
      out[i + 1] = normalized.y;
      out[i + 2] = normalized.z;
    }
  }
}
