function arithmetic(input: number, divisor: number): string {
  const a = input | 0, b = divisor | 0;
  const u = input >>> 0, v = divisor >>> 0;
  const q = a / b, r = a % b;
  const uq = u / v, ur = u % v;
  return [q | 0, Math.trunc(q) | 0, r | 0, Math.trunc(r) | 0,
    uq >>> 0, Math.trunc(uq) >>> 0, ur >>> 0,
    Number.isNaN(q), Number.isNaN(r), Object.is(q, -0), Object.is(r, -0),
    Number.isNaN(uq), Number.isNaN(ur)].join(",");
}

function wider(input: number, divisor: number): string {
  const a = (input >>> 0) + 1099511627776;
  const b = divisor | 0;
  return [(a / b) | 0, Math.trunc(a / b) >>> 0, (a % b) | 0,
    (-a / b) | 0, (-a % b) | 0].join(",");
}

function mutations(input: number): string {
  let a = input | 0;
  let b = 3;
  const q = a / b;
  const r = a % b;
  a = 17;
  b = 2;
  return [q | 0, r | 0, a / b, Math.trunc(a / b) | 0].join(",");
}

function fractions(a: number, b: number): string {
  return [(a / b) | 0, Math.trunc(a / b) | 0, (a % b) | 0,
    Object.is(Math.trunc(a / b), -0)].join(",");
}

function assigned(a: number, b: number): string {
  let value = a | 0;
  value %= b | 0;
  return [value, Number.isNaN(value), Object.is(value, -0)].join(",");
}

function fail(value: number): never {
  throw new Error(String(value));
}

function guarded(input: number, divisor: number): number {
  const a = input | 0, b = divisor | 0;
  let result = 0;
  try {
    result = (a % b) | 0;
    fail(result);
  } catch {
    result += (b % a) | 0;
  } finally {
    result += (a % ((b + 1) | 0)) | 0;
  }
  return result;
}

const values = [0, 1, -1, 2, -2, 3, -3, 127, 255, 65535,
  2147483647, -2147483648, 4294967295, -4294967295];
for (const a of values) {
  for (const b of values) {
    console.log(arithmetic(a, b), wider(a, b), assigned(a, b), guarded(a, b));
  }
  console.log(mutations(a));
}
for (const a of [0, -0, 0.5, -0.5, 1.5, -1.5, 9007199254740992, NaN, Infinity, -Infinity]) {
  for (const b of [0, -0, 0.25, -0.25, 1, -1, NaN, Infinity, -Infinity]) {
    console.log(fractions(a, b));
  }
}

let effects = 0;
console.log((-2147483648 / 3) | 0, (-2147483648 % 3) | 0,
  (2147483647 / -3) | 0, (2147483647 % -3) | 0,
  (-2147483648 / -1) | 0, (-2147483648 / -1) >>> 0,
  (1099511627776 / -3) | 0, (1099511627776 % -3) | 0);
function effect(): number {
  effects++;
  return 17;
}
function unused(): void {
  const quotient = effect() / 0;
  const remainder = Math.trunc(effect() % 0);
  const root = Math.sqrt(effect());
}
unused();
try {
  const quotient = 17n / BigInt(effects - 3);
} catch (error) {
  console.log(error instanceof RangeError);
}
console.log(effects);
