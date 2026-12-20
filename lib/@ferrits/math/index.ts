function approximationTable(): Uint8Array {
  const table = new Uint8Array(192);
  let root = 128;
  for (let bucket = 64; bucket < 256; bucket++) {
    const midpoint = 256 * bucket + 128;
    while ((root + 1) * (root + 1) <= midpoint) root++;
    // Round sqrt(midpoint) using its squared half-integer boundary, exactly.
    const rounded = 4 * midpoint > (2 * root + 1) * (2 * root + 1) ? root + 1 : root;
    table[bucket - 64] = rounded < 256 ? rounded : 255;
  }
  return table;
}

const APPROX = approximationTable();

function bits64(input: bigint): number {
  const n = BigInt.asUintN(64, input);
  const hi = Number(n >> 32n) >>> 0;
  return hi !== 0 ? 64 - Math.clz32(hi) : 32 - Math.clz32(Number(BigInt.asUintN(32, n)));
}

function approximate64(input: bigint): bigint {
  const n = BigInt.asUintN(64, input);
  // For 2^62 <= n < 2^64, the result satisfies (a - 1)^2 < n < (a + 1)^2.
  let a = APPROX[Number(n >> 56n) - 64]! | 0;
  a = ((a << 7) + ((Number(n >> 41n) / a) | 0)) >>> 0;
  return BigInt.asUintN(32, (BigInt(a) << 15n) + (n >> 17n) / BigInt(a));
}

function squareGreater(input: bigint, highInput: bigint, lowInput: bigint): boolean {
  const a = BigInt.asUintN(64, input);
  const high = BigInt.asUintN(64, highInput);
  const low = BigInt.asUintN(64, lowInput);
  const lo = BigInt.asUintN(32, a);
  const hi = a >> 32n;
  const p00 = lo * lo;
  const p01 = lo * hi;
  const p11 = hi * hi;
  const middle = (p00 >> 32n) + (BigInt.asUintN(32, p01) << 1n);
  const squareLow = BigInt.asUintN(64, (middle << 32n) | BigInt.asUintN(32, p00));
  const squareHigh = BigInt.asUintN(64, p11 + ((p01 >> 32n) << 1n) + (middle >> 32n));
  return squareHigh > high || (squareHigh === high && squareLow > low);
}

function sqrt128(highInput: bigint, lowInput: bigint): bigint {
  const high = BigInt.asUintN(64, highInput);
  const low = BigInt.asUintN(64, lowInput);
  if (high === 0n) {
    if (low === 0n) return 0n;
    const shift = BigInt.asUintN(6, BigInt((64 - bits64(low)) & 62));
    const normalized = BigInt.asUintN(64, low << shift);
    const a = BigInt.asUintN(32, approximate64(normalized)) >> (shift >> 1n);
    return BigInt.asUintN(32, a - (a * a > low ? 1n : 0n));
  }
  // An even normalization shift changes the root by an integer power of two.
  const shift = BigInt.asUintN(6, BigInt((64 - bits64(high)) & 62));
  const normalizedHigh = BigInt.asUintN(64, (high << shift) | (low >> (64n - shift)));
  const normalizedLow = BigInt.asUintN(64, low << shift);
  const upper = BigInt.asUintN(32, approximate64(normalizedHigh));
  const numerator = (normalizedHigh << 31n) | (normalizedLow >> 33n);
  const a = (upper << 31n) + numerator / upper;
  // The approximation can reach 2^64; test that carry before taking its low limb.
  const correction = a >= 18446744073709551616n || squareGreater(a, normalizedHigh, normalizedLow);
  return BigInt.asUintN(64, BigInt.asUintN(64, a - (correction ? 1n : 0n)) >> (shift >> 1n));
}

function arbitrarySqrt(n: bigint): bigint {
  let width = 0;
  let top = n;
  while (top >> 64n !== 0n) {
    width += 64;
    top >>= 64n;
  }
  width += bits64(top);
  const c = Math.floor((width - 1) / 2);
  let scale = 1;
  while (scale <= c) scale *= 2;
  let a = 1n;
  let d = 0;
  while (scale > 1) {
    scale /= 2;
    const e = d;
    d = Math.floor(c / scale);
    // The approximation is within one of sqrt(n >> (2 * (c - d))).
    a = (a << BigInt(d - e - 1)) + (n >> BigInt(2 * c - e - d + 1)) / a;
  }
  return a - (a * a > n ? 1n : 0n);
}

export function integerSqrt(n: bigint): bigint {
  if (n < 0n) throw new RangeError("integerSqrt requires a nonnegative argument");
  if (n >> 128n !== 0n) return arbitrarySqrt(n);
  return sqrt128(BigInt.asUintN(64, n >> 64n), BigInt.asUintN(64, n));
}
