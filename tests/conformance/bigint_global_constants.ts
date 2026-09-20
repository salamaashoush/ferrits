const zero = 0n;
const mask = (1n << 80n) - 1n;
let divisor = 3n;

function positive(input: bigint): bigint {
  const value = BigInt.asIntN(64, input);
  if (value <= zero) return zero;
  const result = (value << 32n) / 3n;
  console.log(result, BigInt.asUintN(64, result));
  return result;
}

function masked(input: bigint): bigint {
  const value = input & mask;
  return value / divisor;
}

function initialise(): bigint {
  divisor = -7n;
  return 11n;
}

const later = initialise();
const tail = 0n;
function afterCall(input: bigint): bigint {
  return input + tail + later;
}

for (const input of [0n, 1n, -1n, (1n << 63n) - 1n, 1n << 63n,
  (1n << 128n) + 17n, -(1n << 128n) - 17n]) {
  console.log(positive(input), masked(input), afterCall(input));
}
divisor = 5n;
console.log(masked((1n << 160n) - 1n));
divisor = 0n;
try { console.log(masked(17n)); }
catch (error) { console.log(error instanceof RangeError); }
