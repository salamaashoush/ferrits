import { strictEqual } from "node:assert";

let checks = 0;
function compare(value: number, limit: number): void {
  const rounded = value / 1;
  strictEqual(value < limit, rounded < limit);
  strictEqual(value <= limit, rounded <= limit);
  strictEqual(value > limit, rounded > limit);
  strictEqual(value >= limit, rounded >= limit);
  strictEqual(limit < value, limit < rounded);
  strictEqual(limit <= value, limit <= rounded);
  strictEqual(limit > value, limit > rounded);
  strictEqual(limit >= value, limit >= rounded);
  checks++;
}

function baseAt(index: number): number {
  if (index === 0) return -1073741824 * 4294967296;
  if (index === 1) return -2097152 * 4294967296;
  if (index === 2) return -1;
  if (index === 3) return 0;
  if (index === 4) return 1;
  if (index === 5) return 2097152 * 4294967296;
  return 1073741824 * 4294967296;
}
const offsets = new Int32Array([-2049, -2048, -1025, -1024, -513, -512, -511, -2, -1, 0, 1, 2, 511, 512, 513, 1023, 1024, 1025, 2048, 2049]);
const limits = [NaN, -Infinity, Infinity, -1e100, 1e100, -0, 0, -0.25, 0.25,
  -9223372036854775808, 9223372036854775808];
for (let index = 0; index < 7; index++) {
  const base = baseAt(index);
  for (const offset of offsets) limits.push((base / 1) + offset);
}
for (let index = 0; index < 7; index++) {
  const base = baseAt(index);
  for (const offset of offsets) {
    for (const limit of limits) compare(base + offset, limit);
  }
}
for (const limit of limits) {
  compare(-2147483648 * 4294967296, limit);
  compare(2147483647 * 4294967296 + 4294967295, limit);
}
let state = 4;
for (let i = 0; i < 2000; i++) {
  state = Math.imul(state, 1664525) + 1013904223 | 0;
  const hi = state;
  state = Math.imul(state, 1664525) + 1013904223 | 0;
  const value = hi * 4294967296 + (state >>> 0);
  compare(value, value / 1);
  compare(value, value / 1 + 1024);
  compare(value, value / 1 - 1024);
}
for (const limit of [NaN, -Infinity, -1.5, -0, 0, 0.1, 1, 1.5, 2, 19.25]) {
  let sum = 0;
  for (let i = 0; i < limit; i++) sum += i;
  console.log(limit, sum);
}
console.log("comparisons", checks);
