import { integerSqrt } from "./index.ts";
import { ceilDivide, floorDivide } from "./integer.ts";

export type Rounding = "trunc" | "floor" | "ceil" | "nearest-even" | "nearest-away";

function roundedDivide(n: bigint, d: bigint, mode: Rounding): bigint {
  if (mode === "floor") return floorDivide(n, d);
  if (mode === "ceil") return ceilDivide(n, d);
  const q = n / d;
  if (mode === "trunc") return q;
  const r = n % d;
  const distance = (r < 0n ? -r : r) * 2n;
  const divisor = d < 0n ? -d : d;
  if (distance < divisor || (distance === divisor && mode === "nearest-even" && (q & 1n) === 0n)) return q;
  return q + ((n < 0n) !== (d < 0n) ? -1n : 1n);
}

export class FixedFormat {
  readonly fractionBits: number;
  readonly totalBits: number;
  readonly scale: bigint;
  readonly min: bigint;
  readonly max: bigint;
  private readonly shift: bigint;

  constructor(fractionBits: number, totalBits = 64) {
    if (!Number.isSafeInteger(fractionBits) || !Number.isSafeInteger(totalBits)
      || fractionBits < 0 || totalBits < 1 || fractionBits >= totalBits) {
      throw new RangeError("fixed-point format requires 0 <= fractionBits < totalBits");
    }
    this.fractionBits = fractionBits;
    this.totalBits = totalBits;
    this.shift = BigInt(fractionBits);
    this.scale = 1n << this.shift;
    this.min = -(1n << BigInt(totalBits - 1));
    this.max = -this.min - 1n;
  }

  wrap(raw: bigint): bigint { return BigInt.asIntN(this.totalBits, raw); }

  checked(raw: bigint): bigint {
    if (raw < this.min || raw > this.max) throw new RangeError("fixed-point overflow");
    return raw;
  }

  saturate(raw: bigint): bigint { return raw < this.min ? this.min : raw > this.max ? this.max : raw; }
  fromInteger(value: bigint): bigint { return this.wrap(value << this.shift); }

  fromRatio(numerator: bigint, denominator: bigint, mode: Rounding = "trunc"): bigint {
    return this.wrap(roundedDivide(numerator << this.shift, denominator, mode));
  }

  fromDecimal(text: string, mode: Rounding = "trunc"): bigint {
    const value = text.trim();
    const negative = value.startsWith("-");
    const digits = value.startsWith("-") || value.startsWith("+") ? value.slice(1) : value;
    let point = -1;
    let count = 0;
    for (let i = 0; i < digits.length; i++) {
      const code = digits.charCodeAt(i);
      if (code === 46 && point < 0) point = i;
      else if (code >= 48 && code <= 57) count++;
      else throw new SyntaxError("expected a decimal fixed-point value");
    }
    if (count === 0) throw new SyntaxError("expected a decimal fixed-point value");
    const whole = point < 0 ? digits : digits.slice(0, point);
    const fraction = point < 0 ? "" : digits.slice(point + 1);
    const magnitude = BigInt(whole + fraction);
    return this.fromRatio(negative ? -magnitude : magnitude, 10n ** BigInt(fraction.length), mode);
  }

  toInteger(raw: bigint, mode: Rounding = "trunc"): bigint { return roundedDivide(raw, this.scale, mode); }
  add(a: bigint, b: bigint): bigint { return this.wrap(a + b); }
  subtract(a: bigint, b: bigint): bigint { return this.wrap(a - b); }
  negate(value: bigint): bigint { return this.wrap(-value); }

  multiply(a: bigint, b: bigint, mode: Rounding = "floor"): bigint {
    return this.wrap(mode === "floor" ? (a * b) >> this.shift : roundedDivide(a * b, this.scale, mode));
  }

  divide(a: bigint, b: bigint, mode: Rounding = "trunc"): bigint {
    return this.wrap(roundedDivide(a << this.shift, b, mode));
  }

  sqrt(value: bigint): bigint { return this.wrap(integerSqrt(value << this.shift)); }
}
