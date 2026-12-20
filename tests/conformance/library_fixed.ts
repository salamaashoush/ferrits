import { strictEqual } from "node:assert";
import { FixedFormat, type Rounding } from "../../lib/@ferrits/math/fixed.ts";

function expectError(action: () => void, syntax = false): void {
  let caught = false;
  try { action(); } catch (error) {
    strictEqual(syntax ? error instanceof SyntaxError : error instanceof RangeError, true);
    caught = true;
  }
  strictEqual(caught, true);
}

const format = new FixedFormat(32, 64);
strictEqual(format.scale, 4294967296n);
strictEqual(format.fromDecimal("-1.5"), -6442450944n);
strictEqual(format.fromDecimal(" +.125 "), 536870912n);
strictEqual(format.fromDecimal("7."), 30064771072n);
strictEqual(format.fromRatio(-3n, -2n), 6442450944n);
strictEqual(format.fromDecimal("0.0000000001"), 0n);
strictEqual(format.fromDecimal("0.0000000001", "ceil"), 1n);
strictEqual(format.sqrt(format.fromInteger(9n)), format.fromInteger(3n));
strictEqual(format.wrap(1n << 63n), -(1n << 63n));
strictEqual(format.saturate(1n << 80n), format.max);
strictEqual(format.saturate(-(1n << 80n)), format.min);
strictEqual(format.checked(format.max), format.max);
expectError(() => { format.checked(format.max + 1n); });
expectError(() => { format.divide(1n, 0n); });
expectError(() => { format.sqrt(-1n); });
for (const text of ["", ".", "--1", "0x10", "1e3", "NaN", "1.2.3"]) {
  expectError(() => { format.fromDecimal(text); }, true);
}
for (const fraction of [-1, 1.5, NaN, Infinity, 64]) expectError(() => { new FixedFormat(fraction); });
for (const bits of [-1, 0, 0.5, Infinity]) expectError(() => { new FixedFormat(0, bits); });

const modes: Rounding[] = ["trunc", "floor", "ceil", "nearest-even", "nearest-away"];
const half = new FixedFormat(1, 8);
for (const mode of modes) {
  for (let raw = -15; raw <= 15; raw++) {
    const value = raw / 2;
    let expected = Math.trunc(value);
    if (mode === "floor") expected = Math.floor(value);
    else if (mode === "ceil") expected = Math.ceil(value);
    else if (mode === "nearest-even" || mode === "nearest-away") {
      const abs = Math.abs(value);
      const lower = Math.floor(abs);
      const distance = abs - lower;
      const up = distance > 0.5 || (distance === 0.5 && (mode === "nearest-away" || lower % 2 !== 0));
      expected = Math.sign(value) * (lower + (up ? 1 : 0));
    }
    strictEqual(half.toInteger(BigInt(raw), mode), BigInt(expected));
  }
}

let checks = 0;
for (let fraction = 0; fraction <= 12; fraction++) {
  const f = new FixedFormat(fraction, 32);
  const scale = 2 ** fraction;
  for (let a = -31; a <= 31; a++) {
    for (let b = -31; b <= 31; b++) {
      strictEqual(f.multiply(BigInt(a), BigInt(b)), BigInt(Math.floor(a * b / scale)));
      if (b !== 0) strictEqual(f.divide(BigInt(a), BigInt(b)), BigInt(Math.trunc(a * scale / b)));
      strictEqual(f.add(BigInt(a), BigInt(b)), BigInt(a + b));
      strictEqual(f.subtract(BigInt(a), BigInt(b)), BigInt(a - b));
      checks++;
    }
  }
}
console.log("fixed-point library verification passed", checks);
