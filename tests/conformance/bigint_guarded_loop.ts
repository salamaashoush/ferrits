function ascending(step: bigint): bigint {
  let result = 0n;
  let last = 0n;
  for (let i = 0n; i < 64n; i += step) {
    result = BigInt.asUintN(64, result ^ (12345678901234567890n >> i));
    last = i;
  }
  return result ^ last;
}

function fixed(): bigint {
  let sum = 0n;
  for (let i = 0n; i < 64n; i += 8n) sum = BigInt.asIntN(64, sum + i * i);
  return sum;
}

function descending(): bigint {
  let sum = 0n;
  for (let i = 80n; i >= -20n; i -= 7n) sum = BigInt.asIntN(64, sum + i * i);
  return sum;
}

function changed(value: bigint): bigint {
  let i = 0n;
  while (i < 32n) {
    i += 8n;
    if (i === 16n) i = value;
  }
  return i;
}

function exceptional(): void {
  let last = 99n;
  try {
    for (let i = 0n; i < 4n; i += 1n) last = 10n / (2n - i);
  } catch (error) { console.log(error instanceof RangeError, last); }
}

console.log(fixed(), descending());
for (const step of [1n, 7n, 8n, 32n, 65n, 1n << 150n]) console.log(ascending(step));
for (const value of [17n, 64n, 1n << 200n]) console.log(changed(value));
exceptional();
