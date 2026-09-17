const values = [0n, 1n, -1n, 3n, -3n, 4294967296n, -4294967296n,
  4611686018427387903n, -4611686018427387904n, 9223372036854775807n,
  -9223372036854775808n, 18446744073709551615n, -18446744073709551615n,
  1n << 64n, -(1n << 64n), (1n << 200n) + 19n, -((1n << 200n) + 19n)];
for (const a of values) {
  for (const b of values) {
    console.log(`${a} ${b} ${(a * b) >> 0n} ${(a * b) >> 1n} ${(a * b) >> 32n} ${(a * b) >> 63n} ${(a * b) >> 64n}`);
  }
}
let calls = "";
function operand(name: string, value: bigint): bigint { calls += name; return value; }
console.log((operand("a", -3n) * operand("b", 5n)) >> 1n, calls);
function fail(): bigint { throw new Error("multiply operand"); }
try {
  console.log((fail() * operand("unexpected", 1n)) >> 32n);
} catch (error) {
  if (error instanceof Error) console.log(error.message, calls);
}
