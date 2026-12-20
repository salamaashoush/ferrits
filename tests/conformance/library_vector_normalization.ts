import { strictEqual } from "node:assert";
import { Vector2, Vector3, Vector4 } from "../../lib/@ferrits/math/linear.ts";

let checks = 0;
function unit(length: number): void {
  strictEqual(Math.abs(length - 1) < 1e-15, true);
  checks++;
}
for (const value of [Number.MIN_VALUE, 1e-310, 1e-160, 1e-100, 1, 1e100, 1e160, 1e308, Number.MAX_VALUE]) {
  const v2 = new Vector2(value, -value).normalize();
  const v3 = new Vector3(value, -value, value).normalize();
  const v4 = new Vector4(value, -value, value, -value).normalize();
  unit(v2.length); unit(v3.length); unit(v4.length);
  strictEqual(v2.x > 0 && v2.y < 0, true);
  strictEqual(v3.x > 0 && v3.y < 0 && v3.z > 0, true);
  strictEqual(v4.x > 0 && v4.y < 0 && v4.z > 0 && v4.w < 0, true);
}
const normal = new Vector3(3, 4, 12).normalize();
strictEqual(normal.x, 3 / 13); strictEqual(normal.y, 4 / 13); strictEqual(normal.z, 12 / 13);
strictEqual(new Vector2(3, 4).normalize().x, 0.6);
const zeros = new Vector4(-0, 0, -0, 0).normalize();
strictEqual(Object.is(zeros.x, 0), true); strictEqual(Object.is(zeros.z, 0), true);
strictEqual(Object.is(new Vector2(-0, Number.MIN_VALUE).normalize().x, -0), true);
strictEqual(Object.is(new Vector3(-0, Number.MAX_VALUE, 0).normalize().x, -0), true);
strictEqual(Object.is(new Vector4(-0, Number.MIN_VALUE, 0, 0).normalize().x, -0), true);

const infinity2 = new Vector2(Infinity, -2).normalize();
strictEqual(Number.isNaN(infinity2.x), true); strictEqual(Object.is(infinity2.y, -0), true);
const infinity3 = new Vector3(Infinity, -2, 3).normalize();
strictEqual(Number.isNaN(infinity3.x), true); strictEqual(Object.is(infinity3.y, -0), true); strictEqual(infinity3.z, 0);
const infinity4 = new Vector4(Infinity, -2, 3, -0).normalize();
strictEqual(Number.isNaN(infinity4.x), true); strictEqual(Object.is(infinity4.y, -0), true); strictEqual(infinity4.z, 0);
strictEqual(Object.is(infinity4.w, -0), true);
const nan3 = new Vector3(Infinity, NaN, 3).normalize();
strictEqual(Number.isNaN(nan3.x), true); strictEqual(Number.isNaN(nan3.y), true); strictEqual(Number.isNaN(nan3.z), true);
console.log("vector normalization", checks);
