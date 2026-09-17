function sumGrid(x: number, y: number): number {
  let sum = 0;
  for (let i = 0; i < 20; i++) {
    const a = ((x + i) >>> 0) / 4096;
    const b = ((y + i) >>> 0) / 8192;
    sum += Math.round(a - b);
  }
  return sum;
}

function observed(x: number, negative: boolean): void {
  const value = (x | 0) / 8192;
  const rounded = Math.round(value);
  const copy = rounded;
  let sum = 0;
  if (negative) sum = -0;
  sum += rounded;
  console.log(rounded, Object.is(rounded, -0), Object.is(copy, -0), sum, Object.is(sum, -0));
  const pair = Math.round(value) + Math.round(value);
  console.log(pair, Object.is(pair, -0));
  const integer = -Math.abs(x | 0);
  const unchanged = Math.round(integer);
  console.log(unchanged, Object.is(unchanged, -0));
}

function captured(x: number): void {
  let sum = 0;
  function change(): void { sum = -0; }
  change();
  sum += Math.round((x | 0) / 8192);
  console.log(sum, Object.is(sum, -0));
}

function inexact(value: number): number {
  let sum = 0;
  for (let i = 0; i < 3; i++) sum += Math.round(value / 3);
  return sum;
}

for (const x of [0, 1, -1, 4095, 4096, -4095, -4096, -4097, 8191, 8192,
  -8191, -8192, 2147483647, -2147483648, 4294967295]) {
  for (const y of [0, 1, 4096, 8192, 4294967295]) console.log(sumGrid(x, y));
  observed(x, true);
  observed(x, false);
  captured(x);
  console.log(inexact(x));
}
for (const value of [0.49999999999999994, 0.5, 0.5000000000000001,
  -0.49999999999999994, -0.5, -0.5000000000000001, Number.MIN_VALUE,
  -Number.MIN_VALUE, Number.MAX_VALUE, -Number.MAX_VALUE, Infinity, -Infinity, NaN]) {
  console.log(inexact(value));
}
