import { Matrix, Vector2, Vector3 } from "../../lib/@ferrits/math/linear.ts";
import { Bounds3, Ray3, RayInterval, closestPointOnSegment2, closestPointOnSegment3,
  squaredDistanceToSegment2, squaredDistanceToSegment3, orient2d } from "../../lib/@ferrits/math/geometry.ts";

let checks = 0;
function check(value: boolean, label: string): void {
  if (!value) throw new Error(label);
  checks++;
}
function close(a: number, b: number): void {
  check(Number.isFinite(a) && Math.abs(a - b) <= 1e-12 * Math.max(1, Math.abs(b)), "f64 result");
}
function equal3(a: Vector3, b: Vector3): void {
  check(a.x === b.x && a.y === b.y && a.z === b.z, "vector equality");
}
function rejects(action: () => unknown): void {
  let rejected = false;
  try { action(); } catch (e) { rejected = e instanceof RangeError; }
  check(rejected, "expected RangeError");
}
function interval(hit: RayInterval | null, near: number, far: number): void {
  check(hit !== null, "expected hit");
  if (hit === null) throw new Error("missing interval");
  check(hit.near === near && hit.far === far, "interval endpoints");
}

const lower = new Vector3(-1, -2, -3), upper = new Vector3(1, 2, 3);
const bounds = new Bounds3(lower, upper);
lower.x = 99; upper.y = 99;
bounds.min.x = 88; bounds.max.z = 88;
equal3(bounds.min, new Vector3(-1, -2, -3));
equal3(bounds.max, new Vector3(1, 2, 3));
check(bounds.contains(new Vector3(1, 2, 3)), "closed maximum");
check(bounds.contains(new Vector3(-1, -2, -3)), "closed minimum");
check(!bounds.contains(new Vector3(1.0001, 0, 0)), "outside bounds");
const touching = new Bounds3(new Vector3(1, 2, 3), new Vector3(4, 5, 6));
check(bounds.intersects(touching) && touching.intersects(bounds), "corner tangency");
check(!bounds.intersects(new Bounds3(new Vector3(2, 0, 0), new Vector3(3, 1, 1))), "separated");
equal3(bounds.union(touching).min, bounds.min);
equal3(bounds.union(touching).max, touching.max);
check(new Bounds3(Vector3.zero(), Vector3.zero()).contains(Vector3.zero()), "point bounds");

const origin = new Vector3(-4, 0, 0), direction = new Vector3(2, -0, 0);
const ray = new Ray3(origin, direction);
origin.x = 100; direction.x = -100;
ray.origin.x = 200; ray.direction.x = 200;
equal3(ray.at(2), Vector3.zero());
interval(ray.intersectBounds(bounds), 1.5, 2.5);
interval(ray.intersectBounds(bounds, 2, 2.25), 2, 2.25);
check(ray.intersectBounds(bounds, 3, 4) === null, "parameter clipping");
interval(new Ray3(new Vector3(4, 0, 0), new Vector3(-2, 0, 0)).intersectBounds(bounds), 1.5, 2.5);
interval(new Ray3(new Vector3(-1, 2, 3), new Vector3(-0, 0, 0)).intersectBounds(bounds), 0, Infinity);
check(new Ray3(new Vector3(-1, 2.1, 3), Vector3.zero()).intersectBounds(bounds) === null, "stationary outside");
interval(new Ray3(new Vector3(1, 0, 0), new Vector3(1, 0, 0)).intersectBounds(bounds), 0, 0);
interval(new Ray3(new Vector3(-2, 1, 0), new Vector3(1, 1, 0)).intersectBounds(bounds), 1, 1);
interval(new Ray3(Vector3.zero(), new Vector3(1, 0, 0)).intersectBounds(bounds), 0, 1);
check(new Ray3(new Vector3(2, 0, 0), new Vector3(1, 0, 0)).intersectBounds(bounds) === null, "box behind");
check(Object.is(new RayInterval(-0, -0).near, 0), "interval canonical zero");
check(Object.is(new RayInterval(-0, -0).far, 0), "far canonical zero");
check(Object.is(ray.direction.y, -0), "direction signed zero retained");

interval(ray.intersectPlane(new Vector3(2, 0, 0), 0), 2, 2);
interval(ray.intersectPlane(new Vector3(0, 2, 0), 0, 1, 3), 1, 3);
check(ray.intersectPlane(new Vector3(0, 2, 0), 1) === null, "parallel plane");
check(ray.intersectPlane(new Vector3(1, 0, 0), -5) === null, "plane behind");
check(ray.intersectPlane(new Vector3(1, 0, 0), 0, 0, 1) === null, "plane clipped");
interval(new Ray3(Vector3.zero(), new Vector3(1e-200, 0, 0)).intersectPlane(new Vector3(1, 0, 0), 1e-200), 1, 1);

const a2 = new Vector2(0, 0), b2 = new Vector2(4, 0);
check(closestPointOnSegment2(new Vector2(2, 3), a2, b2).equals(new Vector2(2, 0)), "segment projection 2");
check(closestPointOnSegment2(new Vector2(-2, 3), a2, b2).equals(a2), "segment before");
check(closestPointOnSegment2(new Vector2(6, 3), a2, b2).equals(b2), "segment after");
check(squaredDistanceToSegment2(new Vector2(2, 3), a2, b2) === 9, "distance 2");
const pointSegment = new Vector3(-0, 2, 3);
const closestDegenerate = closestPointOnSegment3(new Vector3(9, 9, 9), pointSegment, pointSegment);
check(Object.is(closestDegenerate.x, -0), "degenerate preserves endpoint zero");
closestDegenerate.y = 55;
check(pointSegment.y === 2, "closest point is independent");
const tiny = closestPointOnSegment2(new Vector2(1e-201, 1e-200), Vector2.zero(), new Vector2(2e-201, 0));
check(tiny.x === 1e-201 && tiny.y === 0, "tiny nonzero segment");
check(squaredDistanceToSegment3(new Vector3(3, 4, 5), Vector3.zero(), new Vector3(0, 0, 10)) === 25, "distance 3");

let randomState = 0x51a1ad1;
function randomInt(range: number): number {
  randomState = (Math.imul(randomState, 1664525) + 1013904223) >>> 0;
  return randomState % range;
}

for (let sample = 0; sample < 128; sample++) {
  const min = new Vector3(randomInt(9) - 4, randomInt(9) - 4, randomInt(9) - 4);
  const max = min.add(new Vector3(randomInt(5), randomInt(5), randomInt(5)));
  const box = new Bounds3(min, max);
  const m = new Matrix(randomInt(7) - 3, randomInt(7) - 3, randomInt(7) - 3, randomInt(9) - 4,
    randomInt(7) - 3, randomInt(7) - 3, randomInt(7) - 3, randomInt(9) - 4,
    randomInt(7) - 3, randomInt(7) - 3, randomInt(7) - 3, randomInt(9) - 4, 0, 0, 0, 1);
  const transformed = box.affineTransform(m);
  let low = new Vector3(Infinity, Infinity, Infinity), high = new Vector3(-Infinity, -Infinity, -Infinity);
  for (let corner = 0; corner < 8; corner++) {
    const p = new Vector3((corner & 1) === 0 ? min.x : max.x,
      (corner & 2) === 0 ? min.y : max.y, (corner & 4) === 0 ? min.z : max.z).transform(m);
    low = new Vector3(Math.min(low.x, p.x), Math.min(low.y, p.y), Math.min(low.z, p.z));
    high = new Vector3(Math.max(high.x, p.x), Math.max(high.y, p.y), Math.max(high.z, p.z));
    check(transformed.contains(p), "transformed corner containment");
  }
  equal3(transformed.min, low); equal3(transformed.max, high);
}

// The oracle enumerates face intersections using integer cross-products,
// independently of the implementation's running slab interval.
for (let sample = 0; sample < 512; sample++) {
  const lo = [randomInt(7) - 3, randomInt(7) - 3, randomInt(7) - 3];
  const hi = [lo[0]! + randomInt(4), lo[1]! + randomInt(4), lo[2]! + randomInt(4)];
  const o = [randomInt(11) - 5, randomInt(11) - 5, randomInt(11) - 5];
  const d = [randomInt(5) - 2, randomInt(5) - 2, randomInt(5) - 2];
  const box = new Bounds3(new Vector3(lo[0]!, lo[1]!, lo[2]!), new Vector3(hi[0]!, hi[1]!, hi[2]!));
  const testRay = new Ray3(new Vector3(o[0]!, o[1]!, o[2]!), new Vector3(d[0]!, d[1]!, d[2]!));
  const inside = box.contains(testRay.origin);
  let first = inside ? 0 : Infinity;
  let last = inside && d[0] === 0 && d[1] === 0 && d[2] === 0 ? Infinity : -Infinity;
  for (let axis = 0; axis < 3; axis++) {
    if (d[axis] === 0) continue;
    for (let side = 0; side < 2; side++) {
      let numerator = (side === 0 ? lo[axis]! : hi[axis]!) - o[axis]!;
      let denominator = d[axis]!;
      if (denominator < 0) { numerator = -numerator; denominator = -denominator; }
      if (numerator < 0) continue;
      let fits = true;
      for (let other = 0; other < 3; other++) {
        const coordinate = o[other]! * denominator + d[other]! * numerator;
        if (coordinate < lo[other]! * denominator || coordinate > hi[other]! * denominator) fits = false;
      }
      if (fits) { first = Math.min(first, numerator / denominator); last = Math.max(last, numerator / denominator); }
    }
  }
  const result = testRay.intersectBounds(box);
  if (last < first) check(result === null, "face oracle miss");
  else interval(result, first, last);
}

for (let sample = 0; sample < 128; sample++) {
  const a = new Vector3(randomInt(11) - 5, randomInt(11) - 5, randomInt(11) - 5);
  const b = new Vector3(randomInt(11) - 5, randomInt(11) - 5, randomInt(11) - 5);
  const p = new Vector3(randomInt(11) - 5, randomInt(11) - 5, randomInt(11) - 5);
  const d = b.subtract(a), offset = p.subtract(a);
  const t = d.lengthSqr === 0 ? 0 : Math.max(0, Math.min(1, offset.dot(d) / d.lengthSqr));
  const expected = a.add(d.scale(t));
  const actual = closestPointOnSegment3(p, a, b);
  close(actual.x, expected.x); close(actual.y, expected.y); close(actual.z, expected.z);
  close(squaredDistanceToSegment3(p, a, b), p.subtract(expected).lengthSqr);
  const reversed = closestPointOnSegment3(p, b, a);
  close(actual.x, reversed.x); close(actual.y, reversed.y); close(actual.z, reversed.z);
}

check(orient2d(0n, 0n, 2n, 0n, 0n, 3n) === 6n, "counterclockwise determinant");
check(orient2d(0n, 0n, 0n, 3n, 2n, 0n) === -6n, "clockwise determinant");
for (const bits of [0n, 63n, 128n, 512n, 2048n]) {
  const scale = 1n << bits;
  for (let sample = 0; sample < 32; sample++) {
    const ax = BigInt(randomInt(101) - 50) * scale, ay = BigInt(randomInt(101) - 50) * scale;
    const bx = BigInt(randomInt(101) - 50) * scale, by = BigInt(randomInt(101) - 50) * scale;
    const cx = BigInt(randomInt(101) - 50) * scale, cy = BigInt(randomInt(101) - 50) * scale;
    const expected = ax * by + bx * cy + cx * ay - ay * bx - by * cx - cy * ax;
    check(orient2d(ax, ay, bx, by, cx, cy) === expected, "shoelace determinant");
    check(orient2d(ax + scale, ay - scale, bx + scale, by - scale, cx + scale, cy - scale) === expected, "translation invariant");
    check(orient2d(ax, ay, cx, cy, bx, by) === -expected, "orientation antisymmetry");
    check(orient2d(ax, ay, bx, by, ax, ay) === 0n, "repeated point");
  }
}

rejects(() => new Bounds3(new Vector3(2, 0, 0), Vector3.one()));
rejects(() => new Bounds3(Vector3.zero(), new Vector3(Infinity, 1, 1)));
rejects(() => bounds.contains(new Vector3(NaN, 0, 0)));
rejects(() => bounds.affineTransform(Matrix.perspective(1, 1, 1, 10)));
rejects(() => bounds.affineTransform(Matrix.scaling(new Vector3(NaN, 1, 1))));
rejects(() => new Bounds3(Vector3.one(), new Vector3(2, 2, 2)).affineTransform(Matrix.scaling(new Vector3(Number.MAX_VALUE, 1, 1))));
rejects(() => new Ray3(Vector3.zero(), new Vector3(Infinity, 0, 0)));
rejects(() => ray.at(Infinity));
rejects(() => ray.at(-1));
rejects(() => new RayInterval(1, 0));
rejects(() => new RayInterval(NaN, Infinity));
rejects(() => new RayInterval(0, NaN));
rejects(() => new RayInterval(Infinity, Infinity));
rejects(() => ray.intersectPlane(Vector3.zero(), 0));
rejects(() => ray.intersectPlane(Vector3.one(), Infinity));
rejects(() => new Ray3(new Vector3(-2, 0, 0), new Vector3(Number.MIN_VALUE, 0, 0)).intersectBounds(bounds));
rejects(() => closestPointOnSegment2(new Vector2(NaN, 0), a2, b2));
rejects(() => closestPointOnSegment3(Vector3.zero(), new Vector3(-Number.MAX_VALUE, 0, 0), new Vector3(Number.MAX_VALUE, 0, 0)));
rejects(() => squaredDistanceToSegment2(new Vector2(Number.MAX_VALUE, 0), Vector2.zero(), Vector2.zero()));

console.log("geometry", checks);
