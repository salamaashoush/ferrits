function show(a: number, b: number): void {
  const lo = Math.min(a, b), hi = Math.max(a, b);
  console.log(lo, hi, Object.is(lo, -0), Object.is(hi, -0));
}

function finite(x: number, y: number): void {
  const a = ((x >>> 0) + 1) / 4096;
  const b = ((y >>> 0) + 1) / 8192;
  const lo = Math.min(a, b);
  const hi = Math.max(a - b, lo);
  console.log(lo, hi, Object.is(lo, -0), Object.is(hi, -0));
  console.log(Math.min(-a, -b), Math.max(-a, -b));
}

function division(x: number): void {
  const n = x >>> 0;
  console.log(Math.min(n / n, 1), Math.max(1 / n, 1));
  const large = (n + 1) * 1e308;
  console.log(Math.min(large - large, 1), Math.max(large - large, 1));
}

function merging(x: number, choose: boolean): void {
  let value = ((x >>> 0) + 1) / 4096;
  if (choose) value = NaN;
  console.log(Math.min(value, 1), Math.max(value, 1));
  let tiny = 1;
  for (let i = 0; i < 1100; i++) tiny *= 0.5;
  const zero = Math.min(tiny, -0);
  console.log(zero, Object.is(zero, -0));
}

function captured(x: number): void {
  let value = ((x >>> 0) + 1) / 4096;
  function change(): void { value = Infinity; }
  change();
  console.log(Math.min(value - value, 1), Math.max(value - value, 1));
}

function zeroSide(x: number): void {
  const value = -((x >>> 0) / 4096);
  const hi = Math.max(value, -1), lo = Math.min(-value, 1);
  const zeroMin = Math.min(value, 0), zeroMax = Math.max(value, 0);
  console.log(hi, lo, Object.is(hi, -0), Object.is(lo, -0));
  console.log(zeroMin, zeroMax, Object.is(zeroMin, -0), Object.is(zeroMax, -0));
}

for (const x of [0, 1, -1, 2147483647, 2147483648, 4294967295]) {
  for (const y of [0, 1, -1, 2147483647, 4294967295]) finite(x, y);
  division(x);
  merging(x, true);
  merging(x, false);
  captured(x);
  zeroSide(x);
}
for (const a of [0, -0, Number.MIN_VALUE, -Number.MIN_VALUE, 1, -1, Infinity, -Infinity, NaN]) {
  for (const b of [0, -0, Number.MIN_VALUE, -Number.MIN_VALUE, 1, -1, Infinity, -Infinity, NaN]) show(a, b);
}
