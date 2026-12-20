import { Matrix, Vector3 } from "../../lib/@ferrits/math/linear.ts";

let checks = 0;
function check(value: boolean, label: string): void {
  if (!value) throw new Error(label);
  checks++;
}

// Mixed absolute/relative f64 error bound, not a performance acceptance margin.
function close(actual: number, expected: number, label: string): void {
  check(Number.isFinite(actual) && Math.abs(actual - expected) <= 1e-11 * Math.max(1, Math.abs(expected)), label);
}

function rows(m: Matrix): number[] {
  return [m.m0, m.m4, m.m8, m.m12, m.m1, m.m5, m.m9, m.m13,
    m.m2, m.m6, m.m10, m.m14, m.m3, m.m7, m.m11, m.m15];
}

function fromRows(a: number[]): Matrix {
  return new Matrix(a[0]!, a[1]!, a[2]!, a[3]!, a[4]!, a[5]!, a[6]!, a[7]!,
    a[8]!, a[9]!, a[10]!, a[11]!, a[12]!, a[13]!, a[14]!, a[15]!);
}

function determinantReference(a: number[]): number {
  let sum = 0;
  for (let i = 0; i < 4; i++) {
    for (let j = 0; j < 4; j++) {
      if (j === i) continue;
      for (let k = 0; k < 4; k++) {
        if (k === i || k === j) continue;
        const l = 6 - i - j - k;
        const inversions = (i > j ? 1 : 0) + (i > k ? 1 : 0) + (i > l ? 1 : 0) +
          (j > k ? 1 : 0) + (j > l ? 1 : 0) + (k > l ? 1 : 0);
        const term = a[i]! * a[4 + j]! * a[8 + k]! * a[12 + l]!;
        sum += inversions % 2 === 0 ? term : -term;
      }
    }
  }
  return sum;
}

function inverseResidual(m: Matrix): void {
  const inverse = m.inverse();
  check(inverse !== null, "expected invertible matrix");
  if (inverse === null) throw new Error("inverse unavailable");
  const a = rows(m);
  const b = rows(inverse);
  for (let row = 0; row < 4; row++) {
    for (let col = 0; col < 4; col++) {
      let ab = 0;
      let ba = 0;
      for (let k = 0; k < 4; k++) {
        ab += a[row * 4 + k]! * b[k * 4 + col]!;
        ba += b[row * 4 + k]! * a[k * 4 + col]!;
      }
      close(ab, row === col ? 1 : 0, "right inverse residual");
      close(ba, row === col ? 1 : 0, "left inverse residual");
    }
  }
  close(m.determinant(), determinantReference(a), "determinant reference");
}

function project(m: Matrix, x: number, y: number, z: number): Vector3 {
  const w = m.m3 * x + m.m7 * y + m.m11 * z + m.m15;
  return new Vector3((m.m0 * x + m.m4 * y + m.m8 * z + m.m12) / w,
    (m.m1 * x + m.m5 * y + m.m9 * z + m.m13) / w,
    (m.m2 * x + m.m6 * y + m.m10 * z + m.m14) / w);
}

function vectorClose(a: Vector3, b: Vector3): void {
  close(a.x, b.x, "vector x");
  close(a.y, b.y, "vector y");
  close(a.z, b.z, "vector z");
}

function rejects(action: () => unknown): void {
  let rejected = false;
  try { action(); } catch (error) { rejected = error instanceof RangeError; }
  check(rejected, "expected RangeError");
}

inverseResidual(Matrix.identity());
inverseResidual(new Matrix(2, 3, 1, 5, 0, 4, -2, 3, 0, 0, -3, 8, 0, 0, 0, 1));
inverseResidual(new Matrix(0, 1, 2, 3, 2, 0, -1, 4, 3, 2, 1, -1, 1, 0, 2, 1));
const tiny = Matrix.scaling(new Vector3(1e-20, 2, 3));
inverseResidual(tiny);
check(tiny.inverse() !== null, "no epsilon singularity cutoff");
check(new Matrix().inverse() === null, "zero matrix singular");
check(new Matrix(1, 2, 3, 4, 1, 2, 3, 4, 0, 1, 2, 0, 0, 0, 0, 1).inverse() === null, "duplicate row singular");
check(Matrix.scaling(new Vector3(1, 0, 1)).inverse() === null, "zero scale singular");
check(Matrix.scaling(new Vector3(NaN, 1, 1)).inverse() === null, "NaN inverse");
check(Matrix.scaling(new Vector3(Infinity, 1, 1)).inverse() === null, "infinite inverse");
check(Matrix.scaling(new Vector3(1e200, 1e200, 1e200)).inverse() === null, "overflowed determinant");
check(Matrix.scaling(new Vector3(1e-200, 1e-200, 1e-200)).inverse() === null, "underflowed determinant");
check(Matrix.scaling(new Vector3(Number.MIN_VALUE, 1, 1)).inverse() === null, "nonfinite inverse coefficients");

const translation = Matrix.translate(new Vector3(2, -3, 5));
const scaling = Matrix.scaling(new Vector3(3, 2, -4));
const point = new Vector3(1, 2, 3);
vectorClose(point.transform(translation.multiply(scaling)), point.transform(translation).transform(scaling));
vectorClose(point.transform(scaling.multiply(translation)), point.transform(scaling).transform(translation));
check(point.transform(translation.multiply(scaling)).x !== point.transform(scaling.multiply(translation)).x, "composition not commutative");

let state = 0x12345678;
function random(): number {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  return state / 4294967296 - 0.5;
}
for (let sample = 0; sample < 256; sample++) {
  const a: number[] = [];
  for (let row = 0; row < 4; row++) {
    for (let col = 0; col < 4; col++) a.push(random() + (row === col ? 4 : 0));
  }
  inverseResidual(fromRows(a));
}

for (const fovy of [0.1, Math.PI / 2, 2.8]) {
  const aspect = 1.7;
  const near = 0.125;
  const far = 900;
  const p = Matrix.perspective(fovy, aspect, near, far);
  close(project(p, 0, 0, -near).z, -1, "perspective near");
  close(project(p, 0, 0, -far).z, 1, "perspective far");
  const y = near * Math.tan(fovy / 2);
  vectorClose(project(p, y * aspect, y, -near), new Vector3(1, 1, -1));
  inverseResidual(p);
}
const ortho = Matrix.orthographic(-3, 7, -5, 2, -4, 20);
vectorClose(project(ortho, -3, -5, 4), new Vector3(-1, -1, -1));
vectorClose(project(ortho, 7, 2, -20), new Vector3(1, 1, 1));
inverseResidual(ortho);

const eye = new Vector3(3, 4, 5);
const target = new Vector3(-2, 1, 0);
const up = new Vector3(0, 7, 1);
const view = Matrix.lookAt(eye, target, up);
vectorClose(eye.transform(view), Vector3.zero());
const targetInView = target.transform(view);
vectorClose(targetInView, new Vector3(0, 0, -eye.distance(target)));
const right = new Vector3(view.m0, view.m4, view.m8);
const vertical = new Vector3(view.m1, view.m5, view.m9);
const backward = new Vector3(view.m2, view.m6, view.m10);
close(right.length, 1, "unit right");
close(vertical.length, 1, "unit vertical");
close(backward.length, 1, "unit backward");
close(right.dot(vertical), 0, "orthogonal basis");
vectorClose(right.cross(vertical), backward);
check(vertical.dot(up) > 0, "up orientation");
close(view.determinant(), 1, "right handed view");
inverseResidual(view);
vectorClose(new Vector3(1, 2, -3).transform(Matrix.lookAt(Vector3.zero(), new Vector3(0, 0, -1), Vector3.up())), new Vector3(1, 2, -3));
vectorClose(eye.transform(Matrix.lookAt(eye, target, new Vector3(0, 7e200, 1e200))), Vector3.zero());

function orthonormal(m: Matrix): void {
  const x = new Vector3(m.m0, m.m4, m.m8);
  const y = new Vector3(m.m1, m.m5, m.m9);
  const z = new Vector3(m.m2, m.m6, m.m10);
  close(x.length, 1, "extreme unit right");
  close(y.length, 1, "extreme unit vertical");
  close(z.length, 1, "extreme unit backward");
  close(x.dot(y), 0, "extreme orthogonal xy");
  close(x.dot(z), 0, "extreme orthogonal xz");
  close(y.dot(z), 0, "extreme orthogonal yz");
  close(m.determinant(), 1, "extreme right handed view");
}
orthonormal(Matrix.lookAt(new Vector3(Number.MIN_VALUE, Number.MIN_VALUE, 0), Vector3.zero(), new Vector3(0, 0, 1)));
orthonormal(Matrix.lookAt(Vector3.zero(), new Vector3(Number.MAX_VALUE, Number.MAX_VALUE, 0), new Vector3(0, 0, 1)));
orthonormal(Matrix.lookAt(Vector3.zero(), new Vector3(0, 0, -1), new Vector3(Number.MAX_VALUE, Number.MAX_VALUE, 0)));
orthonormal(Matrix.lookAt(Vector3.zero(), new Vector3(0, 0, -1), new Vector3(0, Number.MIN_VALUE, 1)));

for (const value of [NaN, Infinity, -Infinity]) {
  rejects(() => Matrix.perspective(value, 1, 1, 10));
  rejects(() => Matrix.perspective(1, value, 1, 10));
  rejects(() => Matrix.perspective(1, 1, value, 10));
  rejects(() => Matrix.perspective(1, 1, 1, value));
  rejects(() => Matrix.orthographic(value, 1, -1, 1, 1, 10));
  rejects(() => Matrix.lookAt(new Vector3(value, 0, 1), Vector3.zero(), Vector3.up()));
  rejects(() => Matrix.lookAt(Vector3.zero(), new Vector3(0, value, -1), Vector3.up()));
  rejects(() => Matrix.lookAt(Vector3.zero(), new Vector3(0, 0, -1), new Vector3(0, value, 0)));
}
rejects(() => Matrix.perspective(0, 1, 1, 10));
rejects(() => Matrix.perspective(Math.PI, 1, 1, 10));
rejects(() => Matrix.perspective(1, 0, 1, 10));
rejects(() => Matrix.perspective(1, 1, 0, 10));
rejects(() => Matrix.perspective(1, 1, 2, 1));
rejects(() => Matrix.perspective(Number.MIN_VALUE, 1, 1, 10));
rejects(() => Matrix.orthographic(1, 1, -1, 1, 1, 10));
rejects(() => Matrix.orthographic(-1, 1, 1, -1, 1, 10));
rejects(() => Matrix.orthographic(-1, 1, -1, 1, 10, 10));
rejects(() => Matrix.orthographic(-1e308, 1e308, -1, 1, 1, 10));
rejects(() => Matrix.lookAt(eye, eye, up));
rejects(() => Matrix.lookAt(eye, target, Vector3.zero()));
rejects(() => Matrix.lookAt(Vector3.zero(), new Vector3(0, 0, -1), new Vector3(0, 0, 2)));
rejects(() => Matrix.lookAt(new Vector3(1e308, 0, 0), new Vector3(-1e308, 0, 0), Vector3.up()));
console.log("matrix library verification passed", checks);
