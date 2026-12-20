import {
  bitLength, ceilDivide, euclideanModulo, floorDivide, gcd, isPowerOfTwo,
  lcm, modPow, nextPowerOfTwo,
} from "../../lib/@ferrits/math/integer.ts";

let checks = 0;
function check(value: boolean, label: string): void {
  if (!value) throw new Error(label);
  checks++;
}

function rejects(action: () => unknown): void {
  let rejected = false;
  try { action(); } catch (error) { rejected = error instanceof RangeError; }
  check(rejected, "expected RangeError");
}

function smallGcd(a: number, b: number): bigint {
  a = Math.abs(a);
  b = Math.abs(b);
  if (a === 0) return BigInt(b);
  if (b === 0) return BigInt(a);
  for (let d = Math.min(a, b); d > 0; d--) {
    if (a % d === 0 && b % d === 0) return BigInt(d);
  }
  throw new Error("unreachable divisor");
}

for (let a = -32; a <= 32; a++) {
  for (let b = -32; b <= 32; b++) {
    const x = BigInt(a);
    const y = BigInt(b);
    const g = gcd(x, y);
    check(g === smallGcd(a, b), "small gcd");
    const expectedLcm = a === 0 || b === 0 ? 0n : BigInt(Math.abs(a * b)) / g;
    check(lcm(x, y) === expectedLcm, "small lcm");
    if (b !== 0) {
      check(floorDivide(x, y) === BigInt(Math.floor(a / b)), "small floor");
      check(ceilDivide(x, y) === BigInt(Math.ceil(a / b)), "small ceil");
      const modulus = Math.abs(b);
      check(euclideanModulo(x, y) === BigInt(((a % modulus) + modulus) % modulus), "small modulo");
    }
  }
}

function checkBits(n: bigint): void {
  const width = n === 0n ? 0 : n.toString(2).length;
  check(bitLength(n) === width, "bit length");
  const power = nextPowerOfTwo(n);
  check(power >= n && (power === 1n || power / 2n < n), "next power bounds");
  check(power.toString(2).slice(1).indexOf("1") === -1, "next power shape");
  const expected = n !== 0n && n.toString(2).slice(1).indexOf("1") === -1;
  check(isPowerOfTwo(n) === expected, "power predicate");
}

checkBits(0n);
check(nextPowerOfTwo(0n) === 1n, "zero next power");
check(!isPowerOfTwo(-1n) && !isPowerOfTwo(-(1n << 256n)), "negative power predicate");
for (let bits = 0n; bits <= 1024n; bits += 1n) {
  const power = 1n << bits;
  checkBits(power - 1n);
  checkBits(power);
  checkBits(power + 1n);
}
checkBits((1n << 16384n) + (1n << 8192n) + 1n);

const factor = (1n << 257n) + 123456789n;
check(gcd(-factor * 35n, factor * 22n) === factor, "wide gcd");
check(lcm(-factor * 35n, factor * 22n) === factor * 770n, "wide lcm");
let previous = 0n;
let current = 1n;
for (let i = 0; i < 1500; i++) {
  const next = previous + current;
  previous = current;
  current = next;
}
check(gcd(previous, current) === 1n, "consecutive Fibonacci gcd");
check(gcd(0n, -factor) === factor && gcd(-factor, 0n) === factor, "wide zero gcd");
check(gcd(0n, 0n) === 0n && lcm(0n, -factor) === 0n, "zero gcd and lcm");

const values = [0n, 1n, -1n, factor, -factor, factor * factor + 17n, -(factor * factor + 17n)];
for (const a of values) {
  for (const b of values) {
    if (b === 0n) continue;
    const floor = floorDivide(a, b);
    const ceil = ceilDivide(a, b);
    const remainder = euclideanModulo(a, b);
    const positiveB = b < 0n ? -b : b;
    check(remainder >= 0n && remainder < positiveB && (a - remainder) % b === 0n, "wide modulo");
    check(b > 0n ? floor * b <= a && (floor + 1n) * b > a : floor * b >= a && (floor + 1n) * b < a, "wide floor");
    check(b > 0n ? ceil * b >= a && (ceil - 1n) * b < a : ceil * b <= a && (ceil - 1n) * b > a, "wide ceil");
    check(ceil === -floorDivide(-a, b), "division duality");
  }
}

for (let base = -12n; base <= 12n; base += 1n) {
  for (let modulus = 1n; modulus <= 20n; modulus += 1n) {
    let product = 1n;
    for (let exponent = 0n; exponent <= 12n; exponent += 1n) {
      const raw = product % modulus;
      const expected = raw < 0n ? raw + modulus : raw;
      check(modPow(base, exponent, modulus) === expected, "small modular power");
      product *= base;
    }
  }
}
const exponent = (1n << 193n) + (1n << 95n) + 17n;
for (const modulus of [1n, 2n, factor, factor + 1n, (1n << 1024n) - 109n]) {
  const base = -factor * factor;
  const a = modPow(base, exponent, modulus);
  const b = modPow(base, exponent + 1n, modulus);
  const raw = a * base % modulus;
  check(b === (raw < 0n ? raw + modulus : raw), "wide power successor");
  check(modPow(base, exponent * 2n, modulus) === a * a % modulus, "wide power doubling");
  check(modPow(base, 0n, modulus) === 1n % modulus, "zero exponent");
  check(a >= 0n && a < modulus, "power range");
}
check(modPow(0n, 0n, 7n) === 1n && modPow(0n, 1n, 7n) === 0n, "zero base");
rejects(() => bitLength(-1n));
rejects(() => nextPowerOfTwo(-1n));
rejects(() => euclideanModulo(1n, 0n));
rejects(() => floorDivide(1n, 0n));
rejects(() => ceilDivide(1n, 0n));
rejects(() => modPow(3n, -1n, 7n));
rejects(() => modPow(3n, -1n, 1n));
rejects(() => modPow(3n, 2n, 0n));
rejects(() => modPow(3n, 2n, -7n));
console.log("integer library verification passed", checks);
