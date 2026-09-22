// The Geometry Interfaces, as `runtime/vendor/w3c/geometry.idl` pins them:
// points, rectangles, quadrilaterals and 4x4 matrices.
//
// They are globals in a page and globals here, through `lib/global/geometry/`,
// and this package is the same classes under a specifier. The 2D context's
// `getTransform` answers a `DOMMatrix` and its `setTransform` takes one.
//
// A matrix is sixteen numbers in the order the standard lists them, `m11`
// to `m44`, which is column-major: `m41` and `m42` are the translation, and
// a point is transformed as `x' = m11 x + m21 y + m31 z + m41 w`. `A.multiply(B)`
// is `A * B`, so `B` applies to a point first.

export interface DOMPointInit {
  x?: number;
  y?: number;
  z?: number;
  w?: number;
}

export interface DOMRectInit {
  x?: number;
  y?: number;
  width?: number;
  height?: number;
}

export interface DOMQuadInit {
  p1?: DOMPointInit;
  p2?: DOMPointInit;
  p3?: DOMPointInit;
  p4?: DOMPointInit;
}

export interface DOMMatrix2DInit {
  a?: number; b?: number; c?: number; d?: number; e?: number; f?: number;
  m11?: number; m12?: number; m21?: number; m22?: number; m41?: number; m42?: number;
}

export interface DOMMatrixInit extends DOMMatrix2DInit {
  m13?: number; m14?: number;
  m23?: number; m24?: number;
  m31?: number; m32?: number; m33?: number; m34?: number;
  m43?: number; m44?: number;
  is2D?: boolean;
}

export interface DOMPointJSON { x: number; y: number; z: number; w: number; }

export interface DOMRectJSON {
  x: number; y: number; width: number; height: number;
  top: number; right: number; bottom: number; left: number;
}

export interface DOMQuadJSON {
  p1: DOMPointJSON; p2: DOMPointJSON; p3: DOMPointJSON; p4: DOMPointJSON;
}

export interface DOMMatrixJSON {
  a: number; b: number; c: number; d: number; e: number; f: number;
  m11: number; m12: number; m13: number; m14: number;
  m21: number; m22: number; m23: number; m24: number;
  m31: number; m32: number; m33: number; m34: number;
  m41: number; m42: number; m43: number; m44: number;
  is2D: boolean; isIdentity: boolean;
}

function domError(name: string, message: string): Error {
  return new Error(name + ": " + message);
}

// ---- points ---------------------------------------------------------------

export class DOMPointReadOnly {
  protected _x: number;
  protected _y: number;
  protected _z: number;
  protected _w: number;

  constructor(x: number = 0, y: number = 0, z: number = 0, w: number = 1) {
    this._x = x;
    this._y = y;
    this._z = z;
    this._w = w;
  }

  static fromPoint(other: DOMPointInit = {}): DOMPointReadOnly {
    return new DOMPointReadOnly(other.x ?? 0, other.y ?? 0, other.z ?? 0, other.w ?? 1);
  }

  get x(): number { return this._x; }
  get y(): number { return this._y; }
  get z(): number { return this._z; }
  get w(): number { return this._w; }

  matrixTransform(matrix: DOMMatrixInit = {}): DOMPoint {
    return DOMMatrixReadOnly.fromMatrix(matrix).transformPoint(this);
  }

  toJSON(): DOMPointJSON {
    return { x: this._x, y: this._y, z: this._z, w: this._w };
  }
}

export class DOMPoint extends DOMPointReadOnly {
  constructor(x: number = 0, y: number = 0, z: number = 0, w: number = 1) {
    super(x, y, z, w);
  }

  static fromPoint(other: DOMPointInit = {}): DOMPoint {
    return new DOMPoint(other.x ?? 0, other.y ?? 0, other.z ?? 0, other.w ?? 1);
  }

  get x(): number { return this._x; }
  set x(value: number) { this._x = value; }
  get y(): number { return this._y; }
  set y(value: number) { this._y = value; }
  get z(): number { return this._z; }
  set z(value: number) { this._z = value; }
  get w(): number { return this._w; }
  set w(value: number) { this._w = value; }
}

// ---- rectangles -----------------------------------------------------------

export class DOMRectReadOnly {
  protected _x: number;
  protected _y: number;
  protected _width: number;
  protected _height: number;

  constructor(x: number = 0, y: number = 0, width: number = 0, height: number = 0) {
    this._x = x;
    this._y = y;
    this._width = width;
    this._height = height;
  }

  static fromRect(other: DOMRectInit = {}): DOMRectReadOnly {
    return new DOMRectReadOnly(other.x ?? 0, other.y ?? 0, other.width ?? 0, other.height ?? 0);
  }

  get x(): number { return this._x; }
  get y(): number { return this._y; }
  get width(): number { return this._width; }
  get height(): number { return this._height; }
  // A negative width or height measures the rectangle the other way, so the
  // edges are the least and the greatest of the two ends.
  get top(): number { return Math.min(this._y, this._y + this._height); }
  get right(): number { return Math.max(this._x, this._x + this._width); }
  get bottom(): number { return Math.max(this._y, this._y + this._height); }
  get left(): number { return Math.min(this._x, this._x + this._width); }

  toJSON(): DOMRectJSON {
    return {
      x: this._x, y: this._y, width: this._width, height: this._height,
      top: this.top, right: this.right, bottom: this.bottom, left: this.left,
    };
  }
}

export class DOMRect extends DOMRectReadOnly {
  constructor(x: number = 0, y: number = 0, width: number = 0, height: number = 0) {
    super(x, y, width, height);
  }

  static fromRect(other: DOMRectInit = {}): DOMRect {
    return new DOMRect(other.x ?? 0, other.y ?? 0, other.width ?? 0, other.height ?? 0);
  }

  get x(): number { return this._x; }
  set x(value: number) { this._x = value; }
  get y(): number { return this._y; }
  set y(value: number) { this._y = value; }
  get width(): number { return this._width; }
  set width(value: number) { this._width = value; }
  get height(): number { return this._height; }
  set height(value: number) { this._height = value; }
}

/// A list of rectangles, which is what a page's layout answers and what a
/// program here can make from rectangles it has.
export class DOMRectList {
  private readonly _rects: DOMRect[];

  constructor(rects: DOMRect[] = []) {
    this._rects = rects.slice();
  }

  get length(): number { return this._rects.length; }

  item(index: number): DOMRect | null {
    const at = Math.trunc(index);
    return at >= 0 && at < this._rects.length ? this._rects[at]! : null;
  }
}

// ---- quadrilaterals -------------------------------------------------------

export class DOMQuad {
  private readonly _p1: DOMPoint;
  private readonly _p2: DOMPoint;
  private readonly _p3: DOMPoint;
  private readonly _p4: DOMPoint;

  constructor(p1: DOMPointInit = {}, p2: DOMPointInit = {}, p3: DOMPointInit = {},
      p4: DOMPointInit = {}) {
    this._p1 = DOMPoint.fromPoint(p1);
    this._p2 = DOMPoint.fromPoint(p2);
    this._p3 = DOMPoint.fromPoint(p3);
    this._p4 = DOMPoint.fromPoint(p4);
  }

  static fromRect(other: DOMRectInit = {}): DOMQuad {
    const x = other.x ?? 0, y = other.y ?? 0;
    const w = other.width ?? 0, h = other.height ?? 0;
    return new DOMQuad({ x, y }, { x: x + w, y }, { x: x + w, y: y + h }, { x, y: y + h });
  }

  static fromQuad(other: DOMQuadInit = {}): DOMQuad {
    return new DOMQuad(other.p1 ?? {}, other.p2 ?? {}, other.p3 ?? {}, other.p4 ?? {});
  }

  get p1(): DOMPoint { return this._p1; }
  get p2(): DOMPoint { return this._p2; }
  get p3(): DOMPoint { return this._p3; }
  get p4(): DOMPoint { return this._p4; }

  /// The least rectangle holding all four points. A NaN coordinate makes
  /// the bounds NaN, which is what `Math.min` over the four says too.
  getBounds(): DOMRect {
    const left = Math.min(this._p1.x, this._p2.x, this._p3.x, this._p4.x);
    const top = Math.min(this._p1.y, this._p2.y, this._p3.y, this._p4.y);
    const right = Math.max(this._p1.x, this._p2.x, this._p3.x, this._p4.x);
    const bottom = Math.max(this._p1.y, this._p2.y, this._p3.y, this._p4.y);
    return new DOMRect(left, top, right - left, bottom - top);
  }

  toJSON(): DOMQuadJSON {
    return { p1: this._p1.toJSON(), p2: this._p2.toJSON(), p3: this._p3.toJSON(),
      p4: this._p4.toJSON() };
  }
}

// ---- matrices -------------------------------------------------------------

/// `A * B` into `out`, which may be either of them.
function multiplyInto(out: Float64Array, a: Float64Array, b: Float64Array): void {
  let r0 = 0, r1 = 0, r2 = 0, r3 = 0, r4 = 0, r5 = 0, r6 = 0, r7 = 0;
  let r8 = 0, r9 = 0, r10 = 0, r11 = 0, r12 = 0, r13 = 0, r14 = 0, r15 = 0;
  for (let col = 0; col < 4; col++) {
    const b0 = b[col * 4]!, b1 = b[col * 4 + 1]!, b2 = b[col * 4 + 2]!, b3 = b[col * 4 + 3]!;
    const c0 = a[0]! * b0 + a[4]! * b1 + a[8]! * b2 + a[12]! * b3;
    const c1 = a[1]! * b0 + a[5]! * b1 + a[9]! * b2 + a[13]! * b3;
    const c2 = a[2]! * b0 + a[6]! * b1 + a[10]! * b2 + a[14]! * b3;
    const c3 = a[3]! * b0 + a[7]! * b1 + a[11]! * b2 + a[15]! * b3;
    if (col === 0) { r0 = c0; r1 = c1; r2 = c2; r3 = c3; }
    else if (col === 1) { r4 = c0; r5 = c1; r6 = c2; r7 = c3; }
    else if (col === 2) { r8 = c0; r9 = c1; r10 = c2; r11 = c3; }
    else { r12 = c0; r13 = c1; r14 = c2; r15 = c3; }
  }
  out[0] = r0; out[1] = r1; out[2] = r2; out[3] = r3;
  out[4] = r4; out[5] = r5; out[6] = r6; out[7] = r7;
  out[8] = r8; out[9] = r9; out[10] = r10; out[11] = r11;
  out[12] = r12; out[13] = r13; out[14] = r14; out[15] = r15;
}

function identity(): Float64Array {
  return new Float64Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
}

/// The rotation by `angle` degrees about the axis `(x, y, z)`, as CSS
/// Transforms writes `rotate3d`.
function rotation(x: number, y: number, z: number, angle: number): Float64Array {
  const length = Math.sqrt(x * x + y * y + z * z);
  const out = identity();
  if (length === 0) return out;
  x /= length; y /= length; z /= length;
  const half = angle * Math.PI / 360;
  const sc = Math.sin(half) * Math.cos(half);
  const sq = Math.sin(half) * Math.sin(half);
  out[0] = 1 - 2 * (y * y + z * z) * sq;
  out[1] = 2 * (x * y * sq + z * sc);
  out[2] = 2 * (x * z * sq - y * sc);
  out[4] = 2 * (x * y * sq - z * sc);
  out[5] = 1 - 2 * (x * x + z * z) * sq;
  out[6] = 2 * (y * z * sq + x * sc);
  out[8] = 2 * (x * z * sq + y * sc);
  out[9] = 2 * (y * z * sq - x * sc);
  out[10] = 1 - 2 * (x * x + y * y) * sq;
  return out;
}

/// The sixteen numbers a `DOMMatrixInit` comes to, and whether it is 2D,
/// with the standard's checks: the 2D names and their long spellings agree,
/// and a matrix said to be 2D has nothing of the third dimension in it.
function fromInit(init: DOMMatrixInit): { m: Float64Array; is2D: boolean } {
  const same = (short: number | undefined, long: number | undefined, name: string): number | undefined => {
    if (short !== undefined && long !== undefined && short !== long
        && !(Number.isNaN(short) && Number.isNaN(long))) {
      throw new TypeError("DOMMatrixInit gives " + name + " two different values");
    }
    return short ?? long;
  };
  const m11 = same(init.a, init.m11, "a") ?? 1;
  const m12 = same(init.b, init.m12, "b") ?? 0;
  const m21 = same(init.c, init.m21, "c") ?? 0;
  const m22 = same(init.d, init.m22, "d") ?? 1;
  const m41 = same(init.e, init.m41, "e") ?? 0;
  const m42 = same(init.f, init.m42, "f") ?? 0;
  const m13 = init.m13 ?? 0, m14 = init.m14 ?? 0, m23 = init.m23 ?? 0, m24 = init.m24 ?? 0;
  const m31 = init.m31 ?? 0, m32 = init.m32 ?? 0, m33 = init.m33 ?? 1, m34 = init.m34 ?? 0;
  const m43 = init.m43 ?? 0, m44 = init.m44 ?? 1;
  const flat = m13 === 0 && m14 === 0 && m23 === 0 && m24 === 0 && m31 === 0 && m32 === 0
    && m33 === 1 && m34 === 0 && m43 === 0 && m44 === 1;
  if (init.is2D === true && !flat) {
    throw new TypeError("a DOMMatrixInit said to be 2D has a third dimension");
  }
  const m = new Float64Array([m11, m12, m13, m14, m21, m22, m23, m24,
    m31, m32, m33, m34, m41, m42, m43, m44]);
  return { m, is2D: init.is2D ?? flat };
}

/// A number as JavaScript prints it, which is what the stringifier writes.
function numberText(n: number): string {
  return String(n);
}

// ---- CSS transform lists, for `setMatrixValue` and a string constructor --

/// A length in pixels, `px` or a bare nought; anything relative is refused,
/// which the standard says of a string with nothing to resolve it against.
function cssLength(text: string): number {
  if (text.endsWith("px")) {
    const n = Number(text.slice(0, -2));
    if (Number.isFinite(n) && text.length > 2) return n;
  }
  const bare = Number(text);
  if (text !== "" && bare === 0) return 0;
  throw domError("SyntaxError", text + " is not an absolute length");
}

function cssNumber(text: string): number {
  const n = Number(text);
  if (text === "" || !Number.isFinite(n)) throw domError("SyntaxError", text + " is not a number");
  return n;
}

/// An angle in degrees.
function cssAngle(text: string): number {
  const units: [string, number][] = [["deg", 1], ["grad", 0.9], ["rad", 180 / Math.PI], ["turn", 360]];
  for (const [unit, scale] of units) {
    if (text.endsWith(unit) && !(unit === "rad" && text.endsWith("grad"))) {
      const n = Number(text.slice(0, text.length - unit.length));
      if (text.length > unit.length && Number.isFinite(n)) return n * scale;
    }
  }
  if (text !== "" && Number(text) === 0) return 0;
  throw domError("SyntaxError", text + " is not an angle");
}

/// A transform list read into one matrix, and whether it stayed 2D.
function parseTransformList(value: string): { m: Float64Array; is2D: boolean } {
  const text = value.trim();
  const out = identity();
  let is2D = true;
  if (text === "" || text === "none") return { m: out, is2D };
  let at = 0;
  while (at < text.length) {
    while (at < text.length && text.charCodeAt(at) === 32) at++;
    if (at >= text.length) break;
    const open = text.indexOf("(", at);
    const close = open < 0 ? -1 : text.indexOf(")", open);
    if (open < 0 || close < 0) throw domError("SyntaxError", value + " is not a transform list");
    const name = text.slice(at, open).trim().toLowerCase();
    const args = text.slice(open + 1, close).split(",").map(a => a.trim());
    const step = identity();
    const need = (n: number[]): void => {
      if (!n.includes(args.length)) throw domError("SyntaxError", name + " takes " + n.join(" or ") + " arguments");
    };
    switch (name) {
      case "matrix": {
        need([6]);
        const v = args.map(cssNumber);
        step[0] = v[0]!; step[1] = v[1]!; step[4] = v[2]!; step[5] = v[3]!;
        step[12] = v[4]!; step[13] = v[5]!;
        break;
      }
      case "matrix3d": {
        need([16]);
        const v = args.map(cssNumber);
        for (let i = 0; i < 16; i++) step[i] = v[i]!;
        is2D = false;
        break;
      }
      case "translate":
        need([1, 2]);
        step[12] = cssLength(args[0]!);
        step[13] = args.length > 1 ? cssLength(args[1]!) : 0;
        break;
      case "translatex": need([1]); step[12] = cssLength(args[0]!); break;
      case "translatey": need([1]); step[13] = cssLength(args[0]!); break;
      case "translatez": need([1]); step[14] = cssLength(args[0]!); is2D = false; break;
      case "translate3d":
        need([3]);
        step[12] = cssLength(args[0]!); step[13] = cssLength(args[1]!); step[14] = cssLength(args[2]!);
        is2D = false;
        break;
      case "scale":
        need([1, 2]);
        step[0] = cssNumber(args[0]!);
        step[5] = args.length > 1 ? cssNumber(args[1]!) : step[0]!;
        break;
      case "scalex": need([1]); step[0] = cssNumber(args[0]!); break;
      case "scaley": need([1]); step[5] = cssNumber(args[0]!); break;
      case "scalez": need([1]); step[10] = cssNumber(args[0]!); is2D = false; break;
      case "scale3d":
        need([3]);
        step[0] = cssNumber(args[0]!); step[5] = cssNumber(args[1]!); step[10] = cssNumber(args[2]!);
        is2D = false;
        break;
      case "rotate": case "rotatez": {
        need([1]);
        const r = rotation(0, 0, 1, cssAngle(args[0]!));
        for (let i = 0; i < 16; i++) step[i] = r[i]!;
        if (name === "rotatez") is2D = false;
        break;
      }
      case "rotatex": case "rotatey": {
        need([1]);
        const r = name === "rotatex" ? rotation(1, 0, 0, cssAngle(args[0]!))
          : rotation(0, 1, 0, cssAngle(args[0]!));
        for (let i = 0; i < 16; i++) step[i] = r[i]!;
        is2D = false;
        break;
      }
      case "rotate3d": {
        need([4]);
        const r = rotation(cssNumber(args[0]!), cssNumber(args[1]!), cssNumber(args[2]!),
          cssAngle(args[3]!));
        for (let i = 0; i < 16; i++) step[i] = r[i]!;
        is2D = false;
        break;
      }
      case "skew":
        need([1, 2]);
        step[4] = Math.tan(cssAngle(args[0]!) * Math.PI / 180);
        step[1] = args.length > 1 ? Math.tan(cssAngle(args[1]!) * Math.PI / 180) : 0;
        break;
      case "skewx": need([1]); step[4] = Math.tan(cssAngle(args[0]!) * Math.PI / 180); break;
      case "skewy": need([1]); step[1] = Math.tan(cssAngle(args[0]!) * Math.PI / 180); break;
      case "perspective": {
        need([1]);
        const d = args[0] === "none" ? 0 : cssLength(args[0]!);
        step[11] = d === 0 ? 0 : -1 / d;
        is2D = false;
        break;
      }
      default:
        throw domError("SyntaxError", name + " is not a transform function");
    }
    multiplyInto(out, out, step);
    at = close + 1;
  }
  return { m: out, is2D };
}

export class DOMMatrixReadOnly {
  protected _m: Float64Array;
  protected _is2D: boolean;

  constructor(init?: string | number[]) {
    if (init === undefined) {
      this._m = identity();
      this._is2D = true;
      return;
    }
    if (typeof init === "string") {
      const parsed = parseTransformList(init);
      this._m = parsed.m;
      this._is2D = parsed.is2D;
      return;
    }
    if (init.length === 6) {
      this._m = identity();
      this._m[0] = init[0]!; this._m[1] = init[1]!; this._m[4] = init[2]!;
      this._m[5] = init[3]!; this._m[12] = init[4]!; this._m[13] = init[5]!;
      this._is2D = true;
      return;
    }
    if (init.length === 16) {
      this._m = new Float64Array(16);
      for (let i = 0; i < 16; i++) this._m[i] = init[i]!;
      this._is2D = false;
      return;
    }
    throw new TypeError("a DOMMatrix is made from six numbers or sixteen, not " + init.length);
  }

  static fromMatrix(other: DOMMatrixInit = {}): DOMMatrixReadOnly {
    const made = fromInit(other);
    const out = new DOMMatrixReadOnly();
    out._m = made.m;
    out._is2D = made.is2D;
    return out;
  }

  static fromFloat32Array(array32: Float32Array): DOMMatrixReadOnly {
    const values: number[] = [];
    for (let i = 0; i < array32.length; i++) values.push(array32[i]!);
    return new DOMMatrixReadOnly(values);
  }

  static fromFloat64Array(array64: Float64Array): DOMMatrixReadOnly {
    const values: number[] = [];
    for (let i = 0; i < array64.length; i++) values.push(array64[i]!);
    return new DOMMatrixReadOnly(values);
  }

  get a(): number { return this._m[0]!; }
  get b(): number { return this._m[1]!; }
  get c(): number { return this._m[4]!; }
  get d(): number { return this._m[5]!; }
  get e(): number { return this._m[12]!; }
  get f(): number { return this._m[13]!; }
  get m11(): number { return this._m[0]!; }
  get m12(): number { return this._m[1]!; }
  get m13(): number { return this._m[2]!; }
  get m14(): number { return this._m[3]!; }
  get m21(): number { return this._m[4]!; }
  get m22(): number { return this._m[5]!; }
  get m23(): number { return this._m[6]!; }
  get m24(): number { return this._m[7]!; }
  get m31(): number { return this._m[8]!; }
  get m32(): number { return this._m[9]!; }
  get m33(): number { return this._m[10]!; }
  get m34(): number { return this._m[11]!; }
  get m41(): number { return this._m[12]!; }
  get m42(): number { return this._m[13]!; }
  get m43(): number { return this._m[14]!; }
  get m44(): number { return this._m[15]!; }
  get is2D(): boolean { return this._is2D; }

  get isIdentity(): boolean {
    const m = this._m;
    for (let i = 0; i < 16; i++) {
      if (m[i] !== (i % 5 === 0 ? 1 : 0)) return false;
    }
    return true;
  }

  private _copy(): DOMMatrix {
    const out = new DOMMatrix();
    out._m = this._m.slice();
    out._is2D = this._is2D;
    return out;
  }

  translate(tx: number = 0, ty: number = 0, tz: number = 0): DOMMatrix {
    return this._copy().translateSelf(tx, ty, tz);
  }

  scale(scaleX: number = 1, scaleY?: number, scaleZ: number = 1, originX: number = 0,
      originY: number = 0, originZ: number = 0): DOMMatrix {
    return this._copy().scaleSelf(scaleX, scaleY, scaleZ, originX, originY, originZ);
  }

  scaleNonUniform(scaleX: number = 1, scaleY: number = 1): DOMMatrix {
    return this._copy().scaleSelf(scaleX, scaleY, 1, 0, 0, 0);
  }

  scale3d(scale: number = 1, originX: number = 0, originY: number = 0,
      originZ: number = 0): DOMMatrix {
    return this._copy().scale3dSelf(scale, originX, originY, originZ);
  }

  rotate(rotX: number = 0, rotY?: number, rotZ?: number): DOMMatrix {
    return this._copy().rotateSelf(rotX, rotY, rotZ);
  }

  rotateFromVector(x: number = 0, y: number = 0): DOMMatrix {
    return this._copy().rotateFromVectorSelf(x, y);
  }

  rotateAxisAngle(x: number = 0, y: number = 0, z: number = 0, angle: number = 0): DOMMatrix {
    return this._copy().rotateAxisAngleSelf(x, y, z, angle);
  }

  skewX(sx: number = 0): DOMMatrix { return this._copy().skewXSelf(sx); }
  skewY(sy: number = 0): DOMMatrix { return this._copy().skewYSelf(sy); }

  multiply(other: DOMMatrixInit = {}): DOMMatrix {
    return this._copy().multiplySelf(other);
  }

  flipX(): DOMMatrix {
    const out = this._copy();
    const flip = identity();
    flip[0] = -1;
    multiplyInto(out._m, out._m, flip);
    return out;
  }

  flipY(): DOMMatrix {
    const out = this._copy();
    const flip = identity();
    flip[5] = -1;
    multiplyInto(out._m, out._m, flip);
    return out;
  }

  inverse(): DOMMatrix { return this._copy().invertSelf(); }

  transformPoint(point: DOMPointInit = {}): DOMPoint {
    const x = point.x ?? 0, y = point.y ?? 0, z = point.z ?? 0, w = point.w ?? 1;
    const m = this._m;
    return new DOMPoint(
      m[0]! * x + m[4]! * y + m[8]! * z + m[12]! * w,
      m[1]! * x + m[5]! * y + m[9]! * z + m[13]! * w,
      m[2]! * x + m[6]! * y + m[10]! * z + m[14]! * w,
      m[3]! * x + m[7]! * y + m[11]! * z + m[15]! * w);
  }

  toFloat32Array(): Float32Array {
    const out = new Float32Array(16);
    for (let i = 0; i < 16; i++) out[i] = this._m[i]!;
    return out;
  }

  toFloat64Array(): Float64Array { return this._m.slice(); }

  /// `matrix(...)` for a 2D matrix and `matrix3d(...)` otherwise, which a
  /// matrix with a NaN or an infinity in it has no way to write.
  toString(): string {
    const m = this._m;
    for (let i = 0; i < 16; i++) {
      if (!Number.isFinite(m[i]!)) {
        throw domError("InvalidStateError", "a matrix with a non-finite element has no string");
      }
    }
    if (this._is2D) {
      return "matrix(" + [m[0]!, m[1]!, m[4]!, m[5]!, m[12]!, m[13]!].map(numberText).join(", ") + ")";
    }
    const values: string[] = [];
    for (let i = 0; i < 16; i++) values.push(numberText(m[i]!));
    return "matrix3d(" + values.join(", ") + ")";
  }

  toJSON(): DOMMatrixJSON {
    const m = this._m;
    return {
      a: m[0]!, b: m[1]!, c: m[4]!, d: m[5]!, e: m[12]!, f: m[13]!,
      m11: m[0]!, m12: m[1]!, m13: m[2]!, m14: m[3]!,
      m21: m[4]!, m22: m[5]!, m23: m[6]!, m24: m[7]!,
      m31: m[8]!, m32: m[9]!, m33: m[10]!, m34: m[11]!,
      m41: m[12]!, m42: m[13]!, m43: m[14]!, m44: m[15]!,
      is2D: this._is2D, isIdentity: this.isIdentity,
    };
  }
}

export class DOMMatrix extends DOMMatrixReadOnly {
  constructor(init?: string | number[]) {
    super(init);
  }

  static fromMatrix(other: DOMMatrixInit = {}): DOMMatrix {
    const made = fromInit(other);
    const out = new DOMMatrix();
    out._m = made.m;
    out._is2D = made.is2D;
    return out;
  }

  static fromFloat32Array(array32: Float32Array): DOMMatrix {
    const values: number[] = [];
    for (let i = 0; i < array32.length; i++) values.push(array32[i]!);
    return new DOMMatrix(values);
  }

  static fromFloat64Array(array64: Float64Array): DOMMatrix {
    const values: number[] = [];
    for (let i = 0; i < array64.length; i++) values.push(array64[i]!);
    return new DOMMatrix(values);
  }

  // Writing an element of the third dimension anything but its identity
  // value makes the matrix 3D, and nothing makes it 2D again but a new one.
  private _set3D(index: number, value: number, rest: number): void {
    this._m[index] = value;
    if (value !== rest) this._is2D = false;
  }

  get a(): number { return this._m[0]!; }
  set a(value: number) { this._m[0] = value; }
  get b(): number { return this._m[1]!; }
  set b(value: number) { this._m[1] = value; }
  get c(): number { return this._m[4]!; }
  set c(value: number) { this._m[4] = value; }
  get d(): number { return this._m[5]!; }
  set d(value: number) { this._m[5] = value; }
  get e(): number { return this._m[12]!; }
  set e(value: number) { this._m[12] = value; }
  get f(): number { return this._m[13]!; }
  set f(value: number) { this._m[13] = value; }
  get m11(): number { return this._m[0]!; }
  set m11(value: number) { this._m[0] = value; }
  get m12(): number { return this._m[1]!; }
  set m12(value: number) { this._m[1] = value; }
  get m13(): number { return this._m[2]!; }
  set m13(value: number) { this._set3D(2, value, 0); }
  get m14(): number { return this._m[3]!; }
  set m14(value: number) { this._set3D(3, value, 0); }
  get m21(): number { return this._m[4]!; }
  set m21(value: number) { this._m[4] = value; }
  get m22(): number { return this._m[5]!; }
  set m22(value: number) { this._m[5] = value; }
  get m23(): number { return this._m[6]!; }
  set m23(value: number) { this._set3D(6, value, 0); }
  get m24(): number { return this._m[7]!; }
  set m24(value: number) { this._set3D(7, value, 0); }
  get m31(): number { return this._m[8]!; }
  set m31(value: number) { this._set3D(8, value, 0); }
  get m32(): number { return this._m[9]!; }
  set m32(value: number) { this._set3D(9, value, 0); }
  get m33(): number { return this._m[10]!; }
  set m33(value: number) { this._set3D(10, value, 1); }
  get m34(): number { return this._m[11]!; }
  set m34(value: number) { this._set3D(11, value, 0); }
  get m41(): number { return this._m[12]!; }
  set m41(value: number) { this._m[12] = value; }
  get m42(): number { return this._m[13]!; }
  set m42(value: number) { this._m[13] = value; }
  get m43(): number { return this._m[14]!; }
  set m43(value: number) { this._set3D(14, value, 0); }
  get m44(): number { return this._m[15]!; }
  set m44(value: number) { this._set3D(15, value, 1); }

  multiplySelf(other: DOMMatrixInit = {}): DOMMatrix {
    const made = fromInit(other);
    multiplyInto(this._m, this._m, made.m);
    if (!made.is2D) this._is2D = false;
    return this;
  }

  preMultiplySelf(other: DOMMatrixInit = {}): DOMMatrix {
    const made = fromInit(other);
    multiplyInto(this._m, made.m, this._m);
    if (!made.is2D) this._is2D = false;
    return this;
  }

  translateSelf(tx: number = 0, ty: number = 0, tz: number = 0): DOMMatrix {
    const step = identity();
    step[12] = tx; step[13] = ty; step[14] = tz;
    multiplyInto(this._m, this._m, step);
    if (tz !== 0) this._is2D = false;
    return this;
  }

  scaleSelf(scaleX: number = 1, scaleY?: number, scaleZ: number = 1, originX: number = 0,
      originY: number = 0, originZ: number = 0): DOMMatrix {
    this.translateSelf(originX, originY, originZ);
    const step = identity();
    step[0] = scaleX; step[5] = scaleY ?? scaleX; step[10] = scaleZ;
    multiplyInto(this._m, this._m, step);
    this.translateSelf(-originX, -originY, -originZ);
    if (scaleZ !== 1 || originZ !== 0) this._is2D = false;
    return this;
  }

  scale3dSelf(scale: number = 1, originX: number = 0, originY: number = 0,
      originZ: number = 0): DOMMatrix {
    this.translateSelf(originX, originY, originZ);
    const step = identity();
    step[0] = scale; step[5] = scale; step[10] = scale;
    multiplyInto(this._m, this._m, step);
    this.translateSelf(-originX, -originY, -originZ);
    if (scale !== 1) this._is2D = false;
    return this;
  }

  /// One angle is a turn in the plane; three are about z, then y, then x,
  /// which is the order the standard composes them in.
  rotateSelf(rotX: number = 0, rotY?: number, rotZ?: number): DOMMatrix {
    let x = rotX, y = rotY ?? 0, z = rotZ ?? 0;
    if (rotY === undefined && rotZ === undefined) {
      z = rotX;
      x = 0;
      y = 0;
    }
    if (z !== 0) multiplyInto(this._m, this._m, rotation(0, 0, 1, z));
    if (y !== 0) multiplyInto(this._m, this._m, rotation(0, 1, 0, y));
    if (x !== 0) multiplyInto(this._m, this._m, rotation(1, 0, 0, x));
    if (x !== 0 || y !== 0) this._is2D = false;
    return this;
  }

  rotateFromVectorSelf(x: number = 0, y: number = 0): DOMMatrix {
    const angle = x === 0 && y === 0 ? 0 : Math.atan2(y, x) * 180 / Math.PI;
    multiplyInto(this._m, this._m, rotation(0, 0, 1, angle));
    return this;
  }

  rotateAxisAngleSelf(x: number = 0, y: number = 0, z: number = 0, angle: number = 0): DOMMatrix {
    multiplyInto(this._m, this._m, rotation(x, y, z, angle));
    if (x !== 0 || y !== 0) this._is2D = false;
    return this;
  }

  skewXSelf(sx: number = 0): DOMMatrix {
    const step = identity();
    step[4] = Math.tan(sx * Math.PI / 180);
    multiplyInto(this._m, this._m, step);
    return this;
  }

  skewYSelf(sy: number = 0): DOMMatrix {
    const step = identity();
    step[1] = Math.tan(sy * Math.PI / 180);
    multiplyInto(this._m, this._m, step);
    return this;
  }

  /// The inverse, or every element NaN where there is none, which also makes
  /// the matrix 3D: the standard's answer for a singular one.
  invertSelf(): DOMMatrix {
    const m = this._m;
    if (this._is2D) {
      const det = m[0]! * m[5]! - m[1]! * m[4]!;
      if (det !== 0 && Number.isFinite(det)) {
        const a = m[0]!, b = m[1]!, c = m[4]!, d = m[5]!, e = m[12]!, f = m[13]!;
        m[0] = d / det; m[1] = -b / det; m[4] = -c / det; m[5] = a / det;
        m[12] = (c * f - d * e) / det; m[13] = (b * e - a * f) / det;
        return this;
      }
    } else if (invert4(m)) {
      return this;
    }
    m.fill(Number.NaN);
    this._is2D = false;
    return this;
  }

  setMatrixValue(transformList: string): DOMMatrix {
    const parsed = parseTransformList(transformList);
    this._m = parsed.m;
    this._is2D = parsed.is2D;
    return this;
  }
}

/// A 4x4 inverse in place, by cofactors, or false where the determinant is
/// nought or not finite.
function invert4(m: Float64Array): boolean {
  const a00 = m[0]!, a01 = m[1]!, a02 = m[2]!, a03 = m[3]!;
  const a10 = m[4]!, a11 = m[5]!, a12 = m[6]!, a13 = m[7]!;
  const a20 = m[8]!, a21 = m[9]!, a22 = m[10]!, a23 = m[11]!;
  const a30 = m[12]!, a31 = m[13]!, a32 = m[14]!, a33 = m[15]!;
  const b00 = a00 * a11 - a01 * a10, b01 = a00 * a12 - a02 * a10;
  const b02 = a00 * a13 - a03 * a10, b03 = a01 * a12 - a02 * a11;
  const b04 = a01 * a13 - a03 * a11, b05 = a02 * a13 - a03 * a12;
  const b06 = a20 * a31 - a21 * a30, b07 = a20 * a32 - a22 * a30;
  const b08 = a20 * a33 - a23 * a30, b09 = a21 * a32 - a22 * a31;
  const b10 = a21 * a33 - a23 * a31, b11 = a22 * a33 - a23 * a32;
  const det = b00 * b11 - b01 * b10 + b02 * b09 + b03 * b08 - b04 * b07 + b05 * b06;
  if (det === 0 || !Number.isFinite(det)) return false;
  const k = 1 / det;
  m[0] = (a11 * b11 - a12 * b10 + a13 * b09) * k;
  m[1] = (a02 * b10 - a01 * b11 - a03 * b09) * k;
  m[2] = (a31 * b05 - a32 * b04 + a33 * b03) * k;
  m[3] = (a22 * b04 - a21 * b05 - a23 * b03) * k;
  m[4] = (a12 * b08 - a10 * b11 - a13 * b07) * k;
  m[5] = (a00 * b11 - a02 * b08 + a03 * b07) * k;
  m[6] = (a32 * b02 - a30 * b05 - a33 * b01) * k;
  m[7] = (a20 * b05 - a22 * b02 + a23 * b01) * k;
  m[8] = (a10 * b10 - a11 * b08 + a13 * b06) * k;
  m[9] = (a01 * b08 - a00 * b10 - a03 * b06) * k;
  m[10] = (a30 * b04 - a31 * b02 + a33 * b00) * k;
  m[11] = (a21 * b02 - a20 * b04 - a23 * b00) * k;
  m[12] = (a11 * b07 - a10 * b09 - a12 * b06) * k;
  m[13] = (a00 * b09 - a01 * b07 + a02 * b06) * k;
  m[14] = (a31 * b01 - a30 * b03 - a32 * b00) * k;
  m[15] = (a20 * b03 - a21 * b01 + a22 * b00) * k;
  return true;
}
