import { strictEqual } from "node:assert";

class Counter { value = 0; }
function guarded(value: bigint): bigint {
  if (value < 0n) throw new RangeError("negative");
  return value * value;
}
function first(value: bigint): bigint { return guarded(value); }
function second(value: bigint): bigint { return first(value); }
function third(value: bigint): bigint { return second(value); }
function bounded(value: bigint): bigint { return third(BigInt.asUintN(16, value)); }

function effect(counter: Counter, value: number): number {
  counter.value++;
  if (value < 0) throw new RangeError("effect");
  return value + counter.value;
}
function effectFirst(counter: Counter, value: number): number { return effect(counter, value); }
function effectSecond(counter: Counter, value: number): number { return effectFirst(counter, value); }
function effectThird(counter: Counter, value: number): number { return effectSecond(counter, value); }

function recursive(value: number): number { return value === 0 ? 0 : 1 + recursive(value - 1); }
function even(value: number): boolean { return value === 0 || odd(value - 1); }
function odd(value: number): boolean { return value !== 0 && even(value - 1); }
const functions = [bounded];
for (const value of [0n, 7n, 65535n, -1n, (1n << 240n) + 19n]) {
  const low = BigInt.asUintN(16, value);
  strictEqual(functions[0]!(value), low * low);
}
strictEqual(third(1n << 130n), 1n << 260n);
let negative = false;
try { third(-1n); } catch (error) { negative = error instanceof RangeError; }
strictEqual(negative, true);
const counter = new Counter();
strictEqual(effectThird(counter, 4), 5);
strictEqual(effectThird(counter, 4), 6);
let trace = "";
try {
  try { effectThird(counter, -1); } finally { trace += "finally"; }
} catch (error) {
  strictEqual(error instanceof RangeError, true);
  trace += ":catch";
}
strictEqual(trace, "finally:catch");
strictEqual(counter.value, 3);
strictEqual(recursive(20), 20);
strictEqual(even(20), true);
strictEqual(odd(20), false);
console.log("transitive inline guards passed");
