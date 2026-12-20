// General vector and matrix math, as chainable classes.
//
// This implementation is hand-written because chaining is what makes these
// worth having and a generator has nothing to say about
// `a.add(b).scale(0.5)`.
//
// **Chaining here is free.** Measured against the compiler this landed on,
// 5,000,000 iterations, `--release`, minimum of fifteen runs:
//
//     vec.ts     a.add(b).scale(0.5)      3.6 ms
//     flat.ts    only a.x / a.y reads     4.0 ms
//     scalar.ts  no class at all          4.0 ms
//
// with zero `ts_alloc` calls inside the loop in all three. The escape analysis
// puts every intermediate on the stack, so a `Vector2` written the way it reads
// costs what the raw scalars cost. That measurement is why these are ordinary
// TypeScript classes and not rows in `ty::BUILTINS`: a builtin carries a
// `dup`/`drop` pair, which makes it a counted heap object, which is slower than
// this and would have cost about 280 exhaustive match arms besides.
//
// So: no `addInPlace`, no out-parameter forms, no scratch-vector API. If a
// version of this file grows one, the escape analysis has regressed and that is
// the bug to fix.
//
// `Matrix` is the exception to "no allocation": it is sixteen numbers and does
// not fit in the flattened calling convention, so it travels through a window.
// It is still an ordinary class.

function normalizationScale(squaredLength: number, x: number, y: number, z: number, w: number): number {
  // Ordinary magnitudes retain the direct sqrt/divide path. Subnormal squared
  // lengths have already lost precision; overflow can still describe a finite direction.
  if (squaredLength >= 2.2250738585072014e-308 && Number.isFinite(squaredLength)) return 1;
  const scale = Math.max(Math.abs(x), Math.abs(y), Math.abs(z), Math.abs(w));
  return scale > 0 && Number.isFinite(scale) ? scale : 1;
}

// ------------------------------------------------------------------- Vector2

export class Vector2 {
  x: number;
  y: number;

  constructor(x = 0, y = 0) {
    this.x = x;
    this.y = y;
  }

  static zero(): Vector2 { return new Vector2(0, 0); }
  static one(): Vector2 { return new Vector2(1, 1); }

  /// A unit vector at this angle in radians, which is what "spawn something
  /// heading that way" is written with.
  static fromAngle(radians: number): Vector2 {
    return new Vector2(Math.cos(radians), Math.sin(radians));
  }

  add(o: Vector2): Vector2 { return new Vector2(this.x + o.x, this.y + o.y); }
  addValue(k: number): Vector2 { return new Vector2(this.x + k, this.y + k); }
  subtract(o: Vector2): Vector2 { return new Vector2(this.x - o.x, this.y - o.y); }
  subtractValue(k: number): Vector2 { return new Vector2(this.x - k, this.y - k); }
  multiply(o: Vector2): Vector2 { return new Vector2(this.x * o.x, this.y * o.y); }
  divide(o: Vector2): Vector2 { return new Vector2(this.x / o.x, this.y / o.y); }
  scale(k: number): Vector2 { return new Vector2(this.x * k, this.y * k); }
  negate(): Vector2 { return new Vector2(-this.x, -this.y); }

  get length(): number { return Math.sqrt(this.x * this.x + this.y * this.y); }
  get lengthSqr(): number { return this.x * this.x + this.y * this.y; }

  dot(o: Vector2): number { return this.x * o.x + this.y * o.y; }
  /// The z of the 3D cross product, which is what tells left from right.
  cross(o: Vector2): number { return this.x * o.y - this.y * o.x; }

  distance(o: Vector2): number {
    const dx = this.x - o.x;
    const dy = this.y - o.y;
    return Math.sqrt(dx * dx + dy * dy);
  }

  distanceSqr(o: Vector2): number {
    const dx = this.x - o.x;
    const dy = this.y - o.y;
    return dx * dx + dy * dy;
  }

  angle(): number { return Math.atan2(this.y, this.x); }
  angleTo(o: Vector2): number { return Math.atan2(o.y - this.y, o.x - this.x); }

  normalize(): Vector2 {
    const squaredLength = this.lengthSqr;
    const scale = normalizationScale(squaredLength, this.x, this.y, 0, 0);
    if (scale === 1) {
      const n = Math.sqrt(squaredLength);
      return n === 0 ? new Vector2(0, 0) : new Vector2(this.x / n, this.y / n);
    }
    const x = this.x / scale, y = this.y / scale;
    const n = Math.sqrt(x * x + y * y);
    return new Vector2(x / n, y / n);
  }

  /// Never longer than `max`, which is how a velocity is capped.
  clampLength(min: number, max: number): Vector2 {
    const n = this.length;
    if (n === 0) return new Vector2(0, 0);
    const k = n < min ? min / n : n > max ? max / n : 1;
    return new Vector2(this.x * k, this.y * k);
  }

  lerp(o: Vector2, t: number): Vector2 {
    return new Vector2(this.x + (o.x - this.x) * t, this.y + (o.y - this.y) * t);
  }

  /// Anticlockwise, in radians, which is the direction raylib's rotations go.
  rotate(radians: number): Vector2 {
    const c = Math.cos(radians);
    const s = Math.sin(radians);
    return new Vector2(this.x * c - this.y * s, this.x * s + this.y * c);
  }

  /// At most `distance` closer to `target`, which is what a homing step is.
  moveTowards(target: Vector2, distance: number): Vector2 {
    const dx = target.x - this.x;
    const dy = target.y - this.y;
    const n = Math.sqrt(dx * dx + dy * dy);
    if (n === 0 || (distance >= 0 && n <= distance)) return new Vector2(target.x, target.y);
    const k = distance / n;
    return new Vector2(this.x + dx * k, this.y + dy * k);
  }

  reflect(normal: Vector2): Vector2 {
    const d = 2 * this.dot(normal);
    return new Vector2(this.x - normal.x * d, this.y - normal.y * d);
  }

  perpendicular(): Vector2 { return new Vector2(-this.y, this.x); }

  equals(o: Vector2): boolean { return this.x === o.x && this.y === o.y; }
  clone(): Vector2 { return new Vector2(this.x, this.y); }
  toString(): string { return `(${this.x}, ${this.y})`; }
}

// ------------------------------------------------------------------- Vector3

export class Vector3 {
  x: number;
  y: number;
  z: number;

  constructor(x = 0, y = 0, z = 0) {
    this.x = x;
    this.y = y;
    this.z = z;
  }

  static zero(): Vector3 { return new Vector3(0, 0, 0); }
  static one(): Vector3 { return new Vector3(1, 1, 1); }
  static up(): Vector3 { return new Vector3(0, 1, 0); }

  add(o: Vector3): Vector3 { return new Vector3(this.x + o.x, this.y + o.y, this.z + o.z); }
  addValue(k: number): Vector3 { return new Vector3(this.x + k, this.y + k, this.z + k); }
  subtract(o: Vector3): Vector3 { return new Vector3(this.x - o.x, this.y - o.y, this.z - o.z); }
  multiply(o: Vector3): Vector3 { return new Vector3(this.x * o.x, this.y * o.y, this.z * o.z); }
  divide(o: Vector3): Vector3 { return new Vector3(this.x / o.x, this.y / o.y, this.z / o.z); }
  scale(k: number): Vector3 { return new Vector3(this.x * k, this.y * k, this.z * k); }
  negate(): Vector3 { return new Vector3(-this.x, -this.y, -this.z); }

  get length(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y + this.z * this.z);
  }

  get lengthSqr(): number {
    return this.x * this.x + this.y * this.y + this.z * this.z;
  }

  dot(o: Vector3): number { return this.x * o.x + this.y * o.y + this.z * o.z; }

  cross(o: Vector3): Vector3 {
    return new Vector3(
      this.y * o.z - this.z * o.y,
      this.z * o.x - this.x * o.z,
      this.x * o.y - this.y * o.x,
    );
  }

  distance(o: Vector3): number {
    const dx = this.x - o.x;
    const dy = this.y - o.y;
    const dz = this.z - o.z;
    return Math.sqrt(dx * dx + dy * dy + dz * dz);
  }

  normalize(): Vector3 {
    const squaredLength = this.lengthSqr;
    const scale = normalizationScale(squaredLength, this.x, this.y, this.z, 0);
    if (scale === 1) {
      const n = Math.sqrt(squaredLength);
      return n === 0 ? new Vector3(0, 0, 0) : new Vector3(this.x / n, this.y / n, this.z / n);
    }
    const x = this.x / scale, y = this.y / scale, z = this.z / scale;
    const n = Math.sqrt(x * x + y * y + z * z);
    return new Vector3(x / n, y / n, z / n);
  }

  lerp(o: Vector3, t: number): Vector3 {
    return new Vector3(
      this.x + (o.x - this.x) * t,
      this.y + (o.y - this.y) * t,
      this.z + (o.z - this.z) * t,
    );
  }

  reflect(normal: Vector3): Vector3 {
    const d = 2 * this.dot(normal);
    return new Vector3(
      this.x - normal.x * d,
      this.y - normal.y * d,
      this.z - normal.z * d,
    );
  }

  moveTowards(target: Vector3, distance: number): Vector3 {
    const d = target.subtract(this);
    const n = d.length;
    if (n === 0 || (distance >= 0 && n <= distance)) {
      return new Vector3(target.x, target.y, target.z);
    }
    return this.add(d.scale(distance / n));
  }

  /// Through a matrix, which is what puts a point where the model is.
  transform(m: Matrix): Vector3 {
    return new Vector3(
      m.m0 * this.x + m.m4 * this.y + m.m8 * this.z + m.m12,
      m.m1 * this.x + m.m5 * this.y + m.m9 * this.z + m.m13,
      m.m2 * this.x + m.m6 * this.y + m.m10 * this.z + m.m14,
    );
  }

  /// By a quaternion, which is what puts a point where the bone is.
  rotateByQuaternion(q: Vector4): Vector3 {
    const x = this.x;
    const y = this.y;
    const z = this.z;
    return new Vector3(
      x * (q.x * q.x + q.w * q.w - q.y * q.y - q.z * q.z)
        + y * (2 * q.x * q.y - 2 * q.w * q.z)
        + z * (2 * q.x * q.z + 2 * q.w * q.y),
      x * (2 * q.w * q.z + 2 * q.x * q.y)
        + y * (q.w * q.w - q.x * q.x + q.y * q.y - q.z * q.z)
        + z * (-2 * q.w * q.x + 2 * q.y * q.z),
      x * (-2 * q.w * q.y + 2 * q.x * q.z)
        + y * (2 * q.w * q.x + 2 * q.y * q.z)
        + z * (q.w * q.w - q.x * q.x - q.y * q.y + q.z * q.z),
    );
  }

  equals(o: Vector3): boolean {
    return this.x === o.x && this.y === o.y && this.z === o.z;
  }

  clone(): Vector3 { return new Vector3(this.x, this.y, this.z); }
  toString(): string { return `(${this.x}, ${this.y}, ${this.z})`; }
}

// ---------------------------------------------------------- Vector4 and Quaternion

// raylib's `Quaternion` is a `typedef` of `Vector4`, and this keeps that: one
// class with the four-component arithmetic on it and the rotation operations
// beside them, rather than two that would have to convert.
export class Vector4 {
  x: number;
  y: number;
  z: number;
  w: number;

  constructor(x = 0, y = 0, z = 0, w = 0) {
    this.x = x;
    this.y = y;
    this.z = z;
    this.w = w;
  }

  static identity(): Vector4 { return new Vector4(0, 0, 0, 1); }

  /// The rotation of `radians` about `axis`, which is what a turn is.
  static fromAxisAngle(axis: Vector3, radians: number): Vector4 {
    const a = axis.normalize();
    const h = radians * 0.5;
    const s = Math.sin(h);
    return new Vector4(a.x * s, a.y * s, a.z * s, Math.cos(h));
  }

  static fromEuler(pitch: number, yaw: number, roll: number): Vector4 {
    const x0 = Math.cos(pitch * 0.5);
    const x1 = Math.sin(pitch * 0.5);
    const y0 = Math.cos(yaw * 0.5);
    const y1 = Math.sin(yaw * 0.5);
    const z0 = Math.cos(roll * 0.5);
    const z1 = Math.sin(roll * 0.5);
    return new Vector4(
      x1 * y0 * z0 - x0 * y1 * z1,
      x0 * y1 * z0 + x1 * y0 * z1,
      x0 * y0 * z1 - x1 * y1 * z0,
      x0 * y0 * z0 + x1 * y1 * z1,
    );
  }

  add(o: Vector4): Vector4 {
    return new Vector4(this.x + o.x, this.y + o.y, this.z + o.z, this.w + o.w);
  }

  subtract(o: Vector4): Vector4 {
    return new Vector4(this.x - o.x, this.y - o.y, this.z - o.z, this.w - o.w);
  }

  scale(k: number): Vector4 {
    return new Vector4(this.x * k, this.y * k, this.z * k, this.w * k);
  }

  get length(): number {
    return Math.sqrt(this.x * this.x + this.y * this.y
                     + this.z * this.z + this.w * this.w);
  }

  dot(o: Vector4): number {
    return this.x * o.x + this.y * o.y + this.z * o.z + this.w * o.w;
  }

  normalize(): Vector4 {
    const squaredLength = this.x * this.x + this.y * this.y + this.z * this.z + this.w * this.w;
    const scale = normalizationScale(squaredLength, this.x, this.y, this.z, this.w);
    if (scale === 1) {
      const n = Math.sqrt(squaredLength);
      return n === 0 ? new Vector4(0, 0, 0, 0)
        : new Vector4(this.x / n, this.y / n, this.z / n, this.w / n);
    }
    const x = this.x / scale, y = this.y / scale, z = this.z / scale, w = this.w / scale;
    const n = Math.sqrt(x * x + y * y + z * z + w * w);
    return new Vector4(x / n, y / n, z / n, w / n);
  }

  /// Composition, and not commutative: `a.multiply(b)` is b then a.
  multiply(o: Vector4): Vector4 {
    return new Vector4(
      this.x * o.w + this.w * o.x + this.y * o.z - this.z * o.y,
      this.y * o.w + this.w * o.y + this.z * o.x - this.x * o.z,
      this.z * o.w + this.w * o.z + this.x * o.y - this.y * o.x,
      this.w * o.w - this.x * o.x - this.y * o.y - this.z * o.z,
    );
  }

  invert(): Vector4 {
    const n = this.x * this.x + this.y * this.y + this.z * this.z + this.w * this.w;
    if (n === 0) return new Vector4(this.x, this.y, this.z, this.w);
    return new Vector4(-this.x / n, -this.y / n, -this.z / n, this.w / n);
  }

  /// Spherical, which is the interpolation an animation wants: a linear one
  /// between two rotations passes through the middle of the sphere and the
  /// model shrinks on the way.
  slerp(o: Vector4, t: number): Vector4 {
    let cos = this.dot(o);
    let target = o;
    if (cos < 0) {
      target = o.scale(-1);
      cos = -cos;
    }
    if (cos > 0.9995) {
      return this.add(target.subtract(this).scale(t)).normalize();
    }
    const theta = Math.acos(cos);
    const sin = Math.sin(theta);
    const a = Math.sin((1 - t) * theta) / sin;
    const b = Math.sin(t * theta) / sin;
    return this.scale(a).add(target.scale(b));
  }

  toMatrix(): Matrix {
    const { x, y, z, w } = this;
    const m = Matrix.identity();
    m.m0 = 1 - 2 * (y * y + z * z);
    m.m1 = 2 * (x * y + z * w);
    m.m2 = 2 * (x * z - y * w);
    m.m4 = 2 * (x * y - z * w);
    m.m5 = 1 - 2 * (x * x + z * z);
    m.m6 = 2 * (y * z + x * w);
    m.m8 = 2 * (x * z + y * w);
    m.m9 = 2 * (y * z - x * w);
    m.m10 = 1 - 2 * (x * x + y * y);
    return m;
  }

  clone(): Vector4 { return new Vector4(this.x, this.y, this.z, this.w); }
  toString(): string { return `(${this.x}, ${this.y}, ${this.z}, ${this.w})`; }
}

export { Vector4 as Quaternion };

// ----------------------------------------------------------------- Rectangle

export class Rectangle {
  x: number;
  y: number;
  width: number;
  height: number;

  constructor(x = 0, y = 0, width = 0, height = 0) {
    this.x = x;
    this.y = y;
    this.width = width;
    this.height = height;
  }

  static from(position: Vector2, size: Vector2): Rectangle {
    return new Rectangle(position.x, position.y, size.x, size.y);
  }

  get position(): Vector2 { return new Vector2(this.x, this.y); }
  get size(): Vector2 { return new Vector2(this.width, this.height); }
  get centre(): Vector2 {
    return new Vector2(this.x + this.width / 2, this.y + this.height / 2);
  }
  get left(): number { return this.x; }
  get right(): number { return this.x + this.width; }
  get top(): number { return this.y; }
  get bottom(): number { return this.y + this.height; }

  contains(p: Vector2): boolean {
    return p.x >= this.x && p.x < this.x + this.width
        && p.y >= this.y && p.y < this.y + this.height;
  }

  overlaps(o: Rectangle): boolean {
    return this.x < o.x + o.width && this.x + this.width > o.x
        && this.y < o.y + o.height && this.y + this.height > o.y;
  }

  offset(d: Vector2): Rectangle {
    return new Rectangle(this.x + d.x, this.y + d.y, this.width, this.height);
  }

  /// Smaller by `k` on every side, which is what a border is drawn inside.
  inset(k: number): Rectangle {
    return new Rectangle(this.x + k, this.y + k, this.width - 2 * k, this.height - 2 * k);
  }

  scale(k: number): Rectangle {
    return new Rectangle(this.x * k, this.y * k, this.width * k, this.height * k);
  }

  clone(): Rectangle {
    return new Rectangle(this.x, this.y, this.width, this.height);
  }

  toString(): string {
    return `[${this.x}, ${this.y} ${this.width}x${this.height}]`;
  }
}

// -------------------------------------------------------------------- Matrix

// Field names follow column-major indices; constructor arguments and raylib's
// struct windows use row order: m0, m4, m8, m12, then m1, m5, m9, m13.
export class Matrix {
  m0: number; m4: number; m8: number; m12: number;
  m1: number; m5: number; m9: number; m13: number;
  m2: number; m6: number; m10: number; m14: number;
  m3: number; m7: number; m11: number; m15: number;

  constructor(
    m0 = 0, m4 = 0, m8 = 0, m12 = 0,
    m1 = 0, m5 = 0, m9 = 0, m13 = 0,
    m2 = 0, m6 = 0, m10 = 0, m14 = 0,
    m3 = 0, m7 = 0, m11 = 0, m15 = 0,
  ) {
    this.m0 = m0; this.m4 = m4; this.m8 = m8; this.m12 = m12;
    this.m1 = m1; this.m5 = m5; this.m9 = m9; this.m13 = m13;
    this.m2 = m2; this.m6 = m6; this.m10 = m10; this.m14 = m14;
    this.m3 = m3; this.m7 = m7; this.m11 = m11; this.m15 = m15;
  }

  static identity(): Matrix {
    return new Matrix(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1);
  }

  static translate(v: Vector3): Matrix {
    const m = Matrix.identity();
    m.m12 = v.x;
    m.m13 = v.y;
    m.m14 = v.z;
    return m;
  }

  static scaling(v: Vector3): Matrix {
    const m = Matrix.identity();
    m.m0 = v.x;
    m.m5 = v.y;
    m.m10 = v.z;
    return m;
  }

  static rotate(axis: Vector3, radians: number): Matrix {
    return Vector4.fromAxisAngle(axis, radians).toMatrix();
  }

  static perspective(fovyRadians: number, aspect: number, near: number, far: number): Matrix {
    if (!Number.isFinite(fovyRadians) || !Number.isFinite(aspect) ||
        !Number.isFinite(near) || !Number.isFinite(far) ||
        fovyRadians <= 0 || fovyRadians >= Math.PI || aspect <= 0 || near <= 0 || far <= near) {
      throw new RangeError("perspective requires finite 0 < fovy < PI, aspect > 0, and 0 < near < far");
    }
    const f = 1 / Math.tan(fovyRadians / 2);
    const range = far - near;
    const result = new Matrix(
      f / aspect, 0, 0, 0,
      0, f, 0, 0,
      0, 0, -(far / range + near / range), -2 * (near * (far / range)),
      0, 0, -1, 0,
    );
    if (!finiteMatrix(result) || result.m0 === 0 || result.m5 === 0 || result.m14 === 0) {
      throw new RangeError("perspective coefficients are not finite and nondegenerate");
    }
    return result;
  }

  static orthographic(left: number, right: number, bottom: number, top: number, near: number, far: number): Matrix {
    const width = right - left;
    const height = top - bottom;
    const depth = far - near;
    if (!Number.isFinite(left) || !Number.isFinite(right) || !Number.isFinite(bottom) ||
        !Number.isFinite(top) || !Number.isFinite(near) || !Number.isFinite(far) ||
        !Number.isFinite(width) || !Number.isFinite(height) || !Number.isFinite(depth) ||
        width <= 0 || height <= 0 || depth <= 0) {
      throw new RangeError("orthographic requires finite ordered bounds and finite extents");
    }
    const result = new Matrix(
      2 / width, 0, 0, -(right / width + left / width),
      0, 2 / height, 0, -(top / height + bottom / height),
      0, 0, -2 / depth, -(far / depth + near / depth),
      0, 0, 0, 1,
    );
    if (!finiteMatrix(result)) throw new RangeError("orthographic coefficients are not finite");
    return result;
  }

  static lookAt(eye: Vector3, target: Vector3, up: Vector3): Matrix {
    if (!Number.isFinite(eye.x) || !Number.isFinite(eye.y) || !Number.isFinite(eye.z) ||
        !Number.isFinite(target.x) || !Number.isFinite(target.y) || !Number.isFinite(target.z) ||
        !Number.isFinite(up.x) || !Number.isFinite(up.y) || !Number.isFinite(up.z)) {
      throw new RangeError("lookAt requires finite vectors");
    }
    const delta = eye.subtract(target);
    if (!Number.isFinite(delta.x) || !Number.isFinite(delta.y) || !Number.isFinite(delta.z) ||
        (delta.x === 0 && delta.y === 0 && delta.z === 0) ||
        (up.x === 0 && up.y === 0 && up.z === 0)) {
      throw new RangeError("lookAt requires a finite nonzero direction and up vector");
    }
    const backward = delta.normalize();
    const cross = up.normalize().cross(backward);
    if (cross.x === 0 && cross.y === 0 && cross.z === 0) {
      throw new RangeError("lookAt up must not be parallel to the viewing direction");
    }
    const right = cross.normalize();
    const vertical = backward.cross(right);
    const result = new Matrix(
      right.x, right.y, right.z, -right.dot(eye),
      vertical.x, vertical.y, vertical.z, -vertical.dot(eye),
      backward.x, backward.y, backward.z, -backward.dot(eye),
      0, 0, 0, 1,
    );
    if (!finiteMatrix(result)) throw new RangeError("lookAt coefficients are not finite");
    return result;
  }

  determinant(): number {
    const s0 = this.m0 * this.m5 - this.m4 * this.m1;
    const s1 = this.m0 * this.m9 - this.m8 * this.m1;
    const s2 = this.m0 * this.m13 - this.m12 * this.m1;
    const s3 = this.m4 * this.m9 - this.m8 * this.m5;
    const s4 = this.m4 * this.m13 - this.m12 * this.m5;
    const s5 = this.m8 * this.m13 - this.m12 * this.m9;
    const c0 = this.m2 * this.m7 - this.m6 * this.m3;
    const c1 = this.m2 * this.m11 - this.m10 * this.m3;
    const c2 = this.m2 * this.m15 - this.m14 * this.m3;
    const c3 = this.m6 * this.m11 - this.m10 * this.m7;
    const c4 = this.m6 * this.m15 - this.m14 * this.m7;
    const c5 = this.m10 * this.m15 - this.m14 * this.m11;
    return s0 * c5 - s1 * c4 + s2 * c3 + s3 * c2 - s4 * c1 + s5 * c0;
  }

  inverse(): Matrix | null {
    if (!finiteMatrix(this)) return null;
    const a = this.m0, b = this.m4, c = this.m8, d = this.m12;
    const e = this.m1, f = this.m5, g = this.m9, h = this.m13;
    const i = this.m2, j = this.m6, k = this.m10, l = this.m14;
    const m = this.m3, n = this.m7, o = this.m11, p = this.m15;
    const s0 = a * f - b * e;
    const s1 = a * g - c * e;
    const s2 = a * h - d * e;
    const s3 = b * g - c * f;
    const s4 = b * h - d * f;
    const s5 = c * h - d * g;
    const c0 = i * n - j * m;
    const c1 = i * o - k * m;
    const c2 = i * p - l * m;
    const c3 = j * o - k * n;
    const c4 = j * p - l * n;
    const c5 = k * p - l * o;
    const determinant = s0 * c5 - s1 * c4 + s2 * c3 + s3 * c2 - s4 * c1 + s5 * c0;
    if (determinant === 0 || !Number.isFinite(determinant)) return null;
    const scale = 1 / determinant;
    const result = new Matrix(
      (f * c5 - g * c4 + h * c3) * scale, (-b * c5 + c * c4 - d * c3) * scale,
      (n * s5 - o * s4 + p * s3) * scale, (-j * s5 + k * s4 - l * s3) * scale,
      (-e * c5 + g * c2 - h * c1) * scale, (a * c5 - c * c2 + d * c1) * scale,
      (-m * s5 + o * s2 - p * s1) * scale, (i * s5 - k * s2 + l * s1) * scale,
      (e * c4 - f * c2 + h * c0) * scale, (-a * c4 + b * c2 - d * c0) * scale,
      (m * s4 - n * s2 + p * s0) * scale, (-i * s4 + j * s2 - l * s0) * scale,
      (-e * c3 + f * c1 - g * c0) * scale, (a * c3 - b * c1 + c * c0) * scale,
      (-m * s3 + n * s1 - o * s0) * scale, (i * s3 - j * s1 + k * s0) * scale,
    );
    return finiteMatrix(result) ? result : null;
  }

  multiply(o: Matrix): Matrix {
    const r = Matrix.identity();
    r.m0 = this.m0 * o.m0 + this.m1 * o.m4 + this.m2 * o.m8 + this.m3 * o.m12;
    r.m1 = this.m0 * o.m1 + this.m1 * o.m5 + this.m2 * o.m9 + this.m3 * o.m13;
    r.m2 = this.m0 * o.m2 + this.m1 * o.m6 + this.m2 * o.m10 + this.m3 * o.m14;
    r.m3 = this.m0 * o.m3 + this.m1 * o.m7 + this.m2 * o.m11 + this.m3 * o.m15;
    r.m4 = this.m4 * o.m0 + this.m5 * o.m4 + this.m6 * o.m8 + this.m7 * o.m12;
    r.m5 = this.m4 * o.m1 + this.m5 * o.m5 + this.m6 * o.m9 + this.m7 * o.m13;
    r.m6 = this.m4 * o.m2 + this.m5 * o.m6 + this.m6 * o.m10 + this.m7 * o.m14;
    r.m7 = this.m4 * o.m3 + this.m5 * o.m7 + this.m6 * o.m11 + this.m7 * o.m15;
    r.m8 = this.m8 * o.m0 + this.m9 * o.m4 + this.m10 * o.m8 + this.m11 * o.m12;
    r.m9 = this.m8 * o.m1 + this.m9 * o.m5 + this.m10 * o.m9 + this.m11 * o.m13;
    r.m10 = this.m8 * o.m2 + this.m9 * o.m6 + this.m10 * o.m10 + this.m11 * o.m14;
    r.m11 = this.m8 * o.m3 + this.m9 * o.m7 + this.m10 * o.m11 + this.m11 * o.m15;
    r.m12 = this.m12 * o.m0 + this.m13 * o.m4 + this.m14 * o.m8 + this.m15 * o.m12;
    r.m13 = this.m12 * o.m1 + this.m13 * o.m5 + this.m14 * o.m9 + this.m15 * o.m13;
    r.m14 = this.m12 * o.m2 + this.m13 * o.m6 + this.m14 * o.m10 + this.m15 * o.m14;
    r.m15 = this.m12 * o.m3 + this.m13 * o.m7 + this.m14 * o.m11 + this.m15 * o.m15;
    return r;
  }

  transpose(): Matrix {
    return new Matrix(
      this.m0, this.m1, this.m2, this.m3,
      this.m4, this.m5, this.m6, this.m7,
      this.m8, this.m9, this.m10, this.m11,
      this.m12, this.m13, this.m14, this.m15,
    );
  }

  get trace(): number { return this.m0 + this.m5 + this.m10 + this.m15; }

  clone(): Matrix {
    return new Matrix(
      this.m0, this.m4, this.m8, this.m12,
      this.m1, this.m5, this.m9, this.m13,
      this.m2, this.m6, this.m10, this.m14,
      this.m3, this.m7, this.m11, this.m15,
    );
  }
}

// -------------------------------------------------------------- free numbers

function finiteMatrix(m: Matrix): boolean {
  return Number.isFinite(m.m0) && Number.isFinite(m.m4) && Number.isFinite(m.m8) && Number.isFinite(m.m12) &&
    Number.isFinite(m.m1) && Number.isFinite(m.m5) && Number.isFinite(m.m9) && Number.isFinite(m.m13) &&
    Number.isFinite(m.m2) && Number.isFinite(m.m6) && Number.isFinite(m.m10) && Number.isFinite(m.m14) &&
    Number.isFinite(m.m3) && Number.isFinite(m.m7) && Number.isFinite(m.m11) && Number.isFinite(m.m15);
}

export const DEG2RAD = Math.PI / 180;
export const RAD2DEG = 180 / Math.PI;

export function clamp(v: number, min: number, max: number): number {
  return v < min ? min : v > max ? max : v;
}

export function lerp(a: number, b: number, t: number): number {
  return a + (b - a) * t;
}

/// Where `v` sits between `a` and `b`, which is `lerp` run backwards.
export function normalize(v: number, a: number, b: number): number {
  return (v - a) / (b - a);
}

export function remap(
  v: number, inA: number, inB: number, outA: number, outB: number,
): number {
  return ((v - inA) / (inB - inA)) * (outB - outA) + outA;
}

/// Into `[min, max)`, keeping the offset: what an angle that has gone past a
/// full turn needs, and what a tiled world wraps a coordinate with.
export function wrap(v: number, min: number, max: number): number {
  return v - (max - min) * Math.floor((v - min) / (max - min));
}
