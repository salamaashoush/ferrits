// raylib's math, as classes a program wants to write.
//
// This is the one file under `lib/ray/` that is not generated, because chaining
// is what makes these worth having and a generator has nothing to say about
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

// --------------------------------------------------------------------- Color

// 0xRRGGBBAA in one number, which is the order `runtime/ray.c` packs and
// unpacks and the order CSS writes. There is one field rather than four,
// because four fields and a packed form beside them is two truths about one
// colour and they drift; the components are computed.
//
// Arithmetic rather than shifts: `255 << 24` is negative in JavaScript's 32-bit
// bitwise operators and the compiler's `number` is an `i64` or a `double`, so
// multiplying is both exact and the same on either representation.
export class Color {
  rgba: number;

  constructor(r = 0, g = 0, b = 0, a = 255) {
    this.rgba = r * 16777216 + g * 65536 + b * 256 + a;
  }

  static of(rgba: number): Color {
    const c = new Color();
    c.rgba = rgba;
    return c;
  }

  /// `#rrggbb` or `#rrggbbaa`, which is how a designer hands over a colour.
  static hex(text: string): Color {
    const s = text.charAt(0) === "#" ? text.slice(1) : text;
    const n = Number.parseInt(s, 16);
    return Color.of(s.length <= 6 ? n * 256 + 255 : n);
  }

  get r(): number { return Math.floor(this.rgba / 16777216) % 256; }
  get g(): number { return Math.floor(this.rgba / 65536) % 256; }
  get b(): number { return Math.floor(this.rgba / 256) % 256; }
  get a(): number { return this.rgba % 256; }

  withAlpha(a: number): Color {
    return new Color(this.r, this.g, this.b, a);
  }

  /// The same colour at a fraction of its opacity, which is what raylib's
  /// `Fade` does without a round trip through C.
  fade(alpha: number): Color {
    return new Color(this.r, this.g, this.b, Math.round(255 * alpha));
  }

  lerp(o: Color, t: number): Color {
    return new Color(
      Math.round(this.r + (o.r - this.r) * t),
      Math.round(this.g + (o.g - this.g) * t),
      Math.round(this.b + (o.b - this.b) * t),
      Math.round(this.a + (o.a - this.a) * t),
    );
  }

  /// Multiplied channel by channel, which is what a tint is.
  tint(o: Color): Color {
    return new Color(
      Math.round((this.r * o.r) / 255),
      Math.round((this.g * o.g) / 255),
      Math.round((this.b * o.b) / 255),
      Math.round((this.a * o.a) / 255),
    );
  }

  brightness(f: number): Color {
    const k = f < -1 ? -1 : f > 1 ? 1 : f;
    const at = (c: number): number => {
      const v = k < 0 ? c * (1 + k) : c + (255 - c) * k;
      return Math.round(v < 0 ? 0 : v > 255 ? 255 : v);
    };
    return new Color(at(this.r), at(this.g), at(this.b), this.a);
  }

  toString(): string {
    return `rgba(${this.r}, ${this.g}, ${this.b}, ${this.a / 255})`;
  }
}

// raylib's own palette, by the names its documentation uses.
export const LIGHTGRAY = new Color(200, 200, 200, 255);
export const GRAY = new Color(130, 130, 130, 255);
export const DARKGRAY = new Color(80, 80, 80, 255);
export const YELLOW = new Color(253, 249, 0, 255);
export const GOLD = new Color(255, 203, 0, 255);
export const ORANGE = new Color(255, 161, 0, 255);
export const PINK = new Color(255, 109, 194, 255);
export const RED = new Color(230, 41, 55, 255);
export const MAROON = new Color(190, 33, 55, 255);
export const GREEN = new Color(0, 228, 48, 255);
export const LIME = new Color(0, 158, 47, 255);
export const DARKGREEN = new Color(0, 117, 44, 255);
export const SKYBLUE = new Color(102, 191, 255, 255);
export const BLUE = new Color(0, 121, 241, 255);
export const DARKBLUE = new Color(0, 82, 172, 255);
export const PURPLE = new Color(200, 122, 255, 255);
export const VIOLET = new Color(135, 60, 190, 255);
export const DARKPURPLE = new Color(112, 31, 126, 255);
export const BEIGE = new Color(211, 176, 131, 255);
export const BROWN = new Color(127, 106, 79, 255);
export const DARKBROWN = new Color(76, 63, 47, 255);
export const WHITE = new Color(255, 255, 255, 255);
export const BLACK = new Color(0, 0, 0, 255);
export const BLANK = new Color(0, 0, 0, 0);
export const MAGENTA = new Color(255, 0, 255, 255);
export const RAYWHITE = new Color(245, 245, 245, 255);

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
    const n = this.length;
    return n === 0 ? new Vector2(0, 0) : new Vector2(this.x / n, this.y / n);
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
    const n = this.length;
    return n === 0 ? new Vector3(0, 0, 0)
                   : new Vector3(this.x / n, this.y / n, this.z / n);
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
    const n = this.length;
    return n === 0 ? new Vector4(0, 0, 0, 0)
                   : new Vector4(this.x / n, this.y / n, this.z / n, this.w / n);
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

// Column-major, in raylib's own field order: `m0 m4 m8 m12` is the first row of
// the matrix and the first four numbers in memory are `m0 m1 m2 m3`, which is
// its first column. The window packing in `./types.ts` is generated from the
// same field list, so the two cannot disagree about which is which.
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
