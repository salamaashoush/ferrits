export function gcd(a: bigint, b: bigint): bigint {
  if (a < 0n) a = -a;
  if (b < 0n) b = -b;
  while (b !== 0n) {
    const remainder = a % b;
    a = b;
    b = remainder;
  }
  return a;
}

export function lcm(a: bigint, b: bigint): bigint {
  if (a === 0n || b === 0n) return 0n;
  const product = (a / gcd(a, b)) * b;
  return product < 0n ? -product : product;
}

export function bitLength(n: bigint): number {
  if (n < 0n) throw new RangeError("bitLength requires a nonnegative argument");
  let stride = 32;
  while (n >> BigInt(stride) !== 0n) stride *= 2;
  let width = 0;
  while (stride >= 32) {
    const high = n >> BigInt(stride);
    if (high !== 0n) {
      n = high;
      width += stride;
    }
    stride /= 2;
  }
  return width + 32 - Math.clz32(Number(n));
}

export function isPowerOfTwo(n: bigint): boolean {
  return n > 0n && (n & (n - 1n)) === 0n;
}

export function nextPowerOfTwo(n: bigint): bigint {
  if (n < 0n) throw new RangeError("nextPowerOfTwo requires a nonnegative argument");
  return n <= 1n ? 1n : 1n << BigInt(bitLength(n - 1n));
}

export function euclideanModulo(a: bigint, b: bigint): bigint {
  const remainder = a % b;
  return remainder < 0n ? remainder + (b < 0n ? -b : b) : remainder;
}

export function floorDivide(a: bigint, b: bigint): bigint {
  const quotient = a / b;
  const remainder = a % b;
  return remainder !== 0n && (a < 0n) !== (b < 0n) ? quotient - 1n : quotient;
}

export function ceilDivide(a: bigint, b: bigint): bigint {
  const quotient = a / b;
  const remainder = a % b;
  return remainder !== 0n && (a < 0n) === (b < 0n) ? quotient + 1n : quotient;
}

// Exponent-dependent branches and BigInt arithmetic are not constant-time.
export function modPow(base: bigint, exponent: bigint, modulus: bigint): bigint {
  if (exponent < 0n) throw new RangeError("modPow requires a nonnegative exponent");
  if (modulus <= 0n) throw new RangeError("modPow requires a positive modulus");
  if (modulus === 1n) return 0n;
  let result = 1n;
  base = euclideanModulo(base, modulus);
  while (exponent !== 0n) {
    if ((exponent & 1n) !== 0n) result = (result * base) % modulus;
    exponent >>= 1n;
    if (exponent !== 0n) base = (base * base) % modulus;
  }
  return result;
}
