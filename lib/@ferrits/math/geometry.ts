import { Matrix, Vector2, Vector3 } from "./linear.ts";

function finite(value: number): number {
  if (!Number.isFinite(value)) throw new RangeError("geometry requires finite coordinates and arithmetic");
  return value;
}

function finite2(v: Vector2): void {
  finite(v.x); finite(v.y);
}

function finite3(v: Vector3): void {
  finite(v.x); finite(v.y); finite(v.z);
}

// Closed bounds; construction snapshots its vectors, and accessors return copies.
export class Bounds3 {
  private readonly lower: Vector3;
  private readonly upper: Vector3;

  constructor(min: Vector3, max: Vector3) {
    finite3(min); finite3(max);
    if (min.x > max.x || min.y > max.y || min.z > max.z) {
      throw new RangeError("bounds minimum must not exceed maximum");
    }
    this.lower = min.clone();
    this.upper = max.clone();
  }

  get min(): Vector3 { return this.lower.clone(); }
  get max(): Vector3 { return this.upper.clone(); }

  contains(point: Vector3): boolean {
    finite3(point);
    return point.x >= this.lower.x && point.x <= this.upper.x &&
      point.y >= this.lower.y && point.y <= this.upper.y &&
      point.z >= this.lower.z && point.z <= this.upper.z;
  }

  intersects(other: Bounds3): boolean {
    return this.lower.x <= other.upper.x && this.upper.x >= other.lower.x &&
      this.lower.y <= other.upper.y && this.upper.y >= other.lower.y &&
      this.lower.z <= other.upper.z && this.upper.z >= other.lower.z;
  }

  union(other: Bounds3): Bounds3 {
    return new Bounds3(
      new Vector3(Math.min(this.lower.x, other.lower.x), Math.min(this.lower.y, other.lower.y), Math.min(this.lower.z, other.lower.z)),
      new Vector3(Math.max(this.upper.x, other.upper.x), Math.max(this.upper.y, other.upper.y), Math.max(this.upper.z, other.upper.z)),
    );
  }

  affineTransform(matrix: Matrix): Bounds3 {
    if (matrix.m3 !== 0 || matrix.m7 !== 0 || matrix.m11 !== 0 || matrix.m15 !== 1) {
      throw new RangeError("bounds transform must be affine");
    }
    return new Bounds3(
      new Vector3(this.extent(matrix.m0, matrix.m4, matrix.m8, matrix.m12, false),
        this.extent(matrix.m1, matrix.m5, matrix.m9, matrix.m13, false),
        this.extent(matrix.m2, matrix.m6, matrix.m10, matrix.m14, false)),
      new Vector3(this.extent(matrix.m0, matrix.m4, matrix.m8, matrix.m12, true),
        this.extent(matrix.m1, matrix.m5, matrix.m9, matrix.m13, true),
        this.extent(matrix.m2, matrix.m6, matrix.m10, matrix.m14, true)),
    );
  }

  private extent(x: number, y: number, z: number, offset: number, maximum: boolean): number {
    finite(x); finite(y); finite(z); finite(offset);
    const px = (x < 0) !== maximum ? this.upper.x : this.lower.x;
    const py = (y < 0) !== maximum ? this.upper.y : this.lower.y;
    const pz = (z < 0) !== maximum ? this.upper.z : this.lower.z;
    return finite(x * px + y * py + z * pz + offset);
  }
}

// Parameters, not distances: directions need not be unit vectors. Endpoints
// are inclusive; the only permitted infinity is an unbounded far endpoint.
export class RayInterval {
  readonly near: number;
  readonly far: number;

  constructor(near: number, far: number) {
    if (!Number.isFinite(near) || near < 0 || Number.isNaN(far) || far < near) {
      throw new RangeError("ray interval must satisfy 0 <= near <= far");
    }
    this.near = near === 0 ? 0 : near;
    this.far = far === 0 ? 0 : far;
  }
}

function slab(origin: number, direction: number, low: number, high: number, interval: RayInterval): RayInterval | null {
  // Both signs of zero mean parallel; multiplying an infinite reciprocal by
  // a boundary's zero displacement would otherwise make the test NaN.
  if (direction === 0) return origin < low || origin > high ? null : interval;
  const a = finite((low - origin) / direction);
  const b = finite((high - origin) / direction);
  const near = Math.max(interval.near, Math.min(a, b));
  const far = Math.min(interval.far, Math.max(a, b));
  return near > far ? null : new RayInterval(near, far);
}

export class Ray3 {
  private readonly start: Vector3;
  private readonly step: Vector3;

  constructor(origin: Vector3, direction: Vector3) {
    finite3(origin); finite3(direction);
    this.start = origin.clone();
    this.step = direction.clone();
  }

  get origin(): Vector3 { return this.start.clone(); }
  get direction(): Vector3 { return this.step.clone(); }

  at(parameter: number): Vector3 {
    finite(parameter);
    if (parameter < 0) throw new RangeError("ray parameter must be nonnegative");
    return new Vector3(finite(this.start.x + this.step.x * parameter),
      finite(this.start.y + this.step.y * parameter), finite(this.start.z + this.step.z * parameter));
  }

  intersectBounds(bounds: Bounds3, near = 0, far = Infinity): RayInterval | null {
    const interval = new RayInterval(near, far);
    const min = bounds.min, max = bounds.max;
    const x = slab(this.start.x, this.step.x, min.x, max.x, interval);
    if (x === null) return null;
    const y = slab(this.start.y, this.step.y, min.y, max.y, x);
    if (y === null) return null;
    return slab(this.start.z, this.step.z, min.z, max.z, y);
  }

  // Plane equation normal.dot(point) = offset. Coplanar rays return the full
  // interval; a unique intersection returns [t,t]. No epsilon classification.
  intersectPlane(normal: Vector3, offset: number, near = 0, far = Infinity): RayInterval | null {
    const interval = new RayInterval(near, far);
    finite3(normal); finite(offset);
    if (normal.x === 0 && normal.y === 0 && normal.z === 0) {
      throw new RangeError("plane normal must be nonzero");
    }
    const denominator = finite(normal.dot(this.step));
    const numerator = finite(offset - finite(normal.dot(this.start)));
    if (denominator === 0) return numerator === 0 ? interval : null;
    const parameter = finite(numerator / denominator);
    return parameter < near || parameter > far ? null : new RayInterval(parameter, parameter);
  }
}

function segmentParameter(px: number, py: number, pz: number, ax: number, ay: number, az: number,
  bx: number, by: number, bz: number): number {
  const dx = finite(bx - ax), dy = finite(by - ay), dz = finite(bz - az);
  const scale = Math.max(Math.abs(dx), Math.abs(dy), Math.abs(dz));
  if (scale === 0) return 0;
  // Scaling before the dot products keeps tiny nonzero segments from becoming
  // zero-length merely because squaring their components underflows.
  const x = dx / scale, y = dy / scale, z = dz / scale;
  const qx = finite((px - ax) / scale), qy = finite((py - ay) / scale), qz = finite((pz - az) / scale);
  const parameter = finite((qx * x + qy * y + qz * z) / (x * x + y * y + z * z));
  return Math.max(0, Math.min(1, parameter));
}

export function closestPointOnSegment2(point: Vector2, start: Vector2, end: Vector2): Vector2 {
  finite2(point); finite2(start); finite2(end);
  const t = segmentParameter(point.x, point.y, 0, start.x, start.y, 0, end.x, end.y, 0);
  if (t === 0) return start.clone();
  if (t === 1) return end.clone();
  return new Vector2(finite((1 - t) * start.x + t * end.x), finite((1 - t) * start.y + t * end.y));
}

export function closestPointOnSegment3(point: Vector3, start: Vector3, end: Vector3): Vector3 {
  finite3(point); finite3(start); finite3(end);
  const t = segmentParameter(point.x, point.y, point.z, start.x, start.y, start.z, end.x, end.y, end.z);
  if (t === 0) return start.clone();
  if (t === 1) return end.clone();
  return new Vector3(finite((1 - t) * start.x + t * end.x), finite((1 - t) * start.y + t * end.y),
    finite((1 - t) * start.z + t * end.z));
}

export function squaredDistanceToSegment2(point: Vector2, start: Vector2, end: Vector2): number {
  const closest = closestPointOnSegment2(point, start, end);
  return finite(point.distanceSqr(closest));
}

export function squaredDistanceToSegment3(point: Vector3, start: Vector3, end: Vector3): number {
  const closest = closestPointOnSegment3(point, start, end);
  return finite(point.subtract(closest).lengthSqr);
}

// Positive is counterclockwise in coordinates with +y upward. The result is
// twice the signed area, with the square of the input's fixed-point scale.
export function orient2d(ax: bigint, ay: bigint, bx: bigint, by: bigint, cx: bigint, cy: bigint): bigint {
  return (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
}
