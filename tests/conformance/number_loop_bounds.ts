function numbers(limit: number): number {
  let sum = 0;
  for (let i = 0; i < limit; i++) {
    let a = Math.imul(i + 3, i + 17);
    a = Math.imul(a ^ (a >>> 15), a | 1);
    const b = Math.imul(a ^ (a >>> 7), a | 61);
    sum = (sum + (a ^ b)) >>> 0;
    if (i === 11) break;
  }
  return sum;
}

function integers(limit: number): bigint {
  let sum = (1n << 64n) - 1n;
  for (let i = 0; i < limit; i++) {
    const value = BigInt(Math.imul(i + 7, i + 19));
    sum = BigInt.asUintN(64, sum + value * value);
    if (i === 11) break;
  }
  return sum;
}

function changing(limit: number): number {
  const stop = (): void => { limit = 0; };
  let sum = 0;
  for (let i = 0; i < limit; i++) {
    sum += i;
    if (i === 2) stop();
    if (i === 11) break;
  }
  return sum;
}

const limits = [0, -0, -1, 0.25, 1, 1.25, 7, 11.5, 12, Number.NaN,
  Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, Number.MAX_VALUE,
  -Number.MAX_VALUE, 9007199254740991, 9223372036854775808];
for (const limit of limits) console.log(limit, numbers(limit), integers(limit), changing(limit));
