function calculate(a: bigint, b: bigint): void {
  console.log(BigInt.asIntN(64, (a * b) >> 32n));
  console.log(BigInt.asUintN(64, ((a + b) * (a - b)) >> 17n));
  console.log(BigInt.asIntN(63, (~a ^ b) + -(a & b)));
  console.log(BigInt.asUintN(32, ((a | b) << 7n) - (a >> 63n)));
  console.log(BigInt.asIntN(8, (a << -91n) + (b >> -47n)));
  console.log(BigInt.asUintN(64, (a * b) >> 64n));
  console.log(BigInt.asIntN(64, (a * b) >> 65n));
  console.log(BigInt.asIntN(1, a * b + a - b));
}

const values = [0n, 1n, -1n];
for (let bits = 1n; bits <= 1024n; bits *= 2n) {
  const power = 1n << bits;
  values.push(power - 1n, power, power + 1n, -power - 1n, -power, -power + 1n);
}
for (let i = 0; i < values.length; i++) {
  for (let j = 0; j < values.length; j++) calculate(values[i]!, values[j]!);
}
let random = 0x123456789abcdef0123456789abcdefn;
for (let i = 0; i < 128; i++) {
  const previous = random;
  random = BigInt.asUintN(256, random * 6364136223846793005n + 1442695040888963407n);
  calculate(previous, random);
  calculate(-previous, random);
}

let state = 7n;
function change(): bigint { state = 13n; return 5n; }
console.log(BigInt.asIntN(64, (state * change()) >> 1n), state);
const trace: string[] = [];
function operand(name: string, value: bigint): bigint { trace.push(name); return value; }
console.log(BigInt.asUintN(64, (operand("a", -123n) * operand("b", 456n)) >> 3n));
try {
  console.log(BigInt.asIntN(64, operand("c", 1n) + operand("d", 3n) / operand("e", 0n)));
} catch (error) { console.log(error instanceof RangeError); }
console.log(trace.join(","));
