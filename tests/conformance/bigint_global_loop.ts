const zero = 0n;
let divisor = 2n;

function descend(value: bigint): bigint {
  if (value <= zero) return zero;
  const scaled = value << 16n;
  let root = 1n << 40n;
  let next = (root + scaled / root) >> 1n;
  while (next < root) {
    root = next;
    next = (root + scaled / root) >> 1n;
  }
  return root;
}

function divide(value: bigint): bigint {
  return value / divisor;
}

for (const value of [0n, 1n, -1n, 17n, 2147483647n, 9223372036854775807n]) {
  console.log(descend(BigInt.asIntN(64, value)));
  console.log(divide(value));
}
divisor = 3n;
console.log(divide(100n));
divisor = 0n;
try { console.log(divide(100n)); }
catch (error) { console.log(error instanceof RangeError); }
console.log(descend(1n << 140n));
