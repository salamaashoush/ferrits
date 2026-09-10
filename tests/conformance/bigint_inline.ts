// A `bigint` that fits sixty-two bits is a word in the runtime and the limbs
// past that, so every operation is tried on values just inside and just
// outside that boundary, both signs and zero, with the answers that cross it
// each way. A `Map` keyed by one and a scan of a `bigint[]` compare by value,
// which they did not before the word: two allocations of one value were two
// keys.
const edge = [0n, 1n, -1n, 2n, -2n, 4611686018427387903n, -4611686018427387904n, 4611686018427387904n, -4611686018427387905n,
  9223372036854775807n, -9223372036854775808n, 9223372036854775808n, 18446744073709551615n, 18446744073709551616n,
  1000000000n, 1700000000000000000n, -1700000000000000000n, 123456789012345678901234567890n, -123456789012345678901234567890n, 7n, -7n, 3n];
const out: string[] = [];
for (const a of edge) {
  for (const b of edge) {
    out.push(`${a}+${b}=${a + b}`, `${a}-${b}=${a - b}`, `${a}*${b}=${a * b}`);
    if (b !== 0n) out.push(`${a}/${b}=${a / b}`, `${a}%${b}=${a % b}`);
    out.push(`${a}&${b}=${a & b}`, `${a}|${b}=${a | b}`, `${a}^${b}=${a ^ b}`);
    out.push(`cmp=${a < b} ${a > b} ${a === b} ${a <= b}`);
  }
  out.push(`-${a}=${-a}`, `~${a}=${~a}`, `${a}<<3=${a << 3n}`, `${a}>>3=${a >> 3n}`, `${a}<<62=${a << 62n}`, `${a}>>62=${a >> 62n}`, `${a}<<-2=${a << -2n}`, `${a}>>-2=${a >> -2n}`);
  out.push(`str=${a.toString()} hex=${a.toString(16)} b2=${a.toString(2)} n=${Number(a)}`);
  out.push(`u64=${BigInt.asUintN(64, a)} i64=${BigInt.asIntN(64, a)} u8=${BigInt.asUintN(8, a)} i8=${BigInt.asIntN(8, a)} i62=${BigInt.asIntN(62, a)}`);
  out.push(`pow2=${a ** 2n} pow0=${a ** 0n}`);
}
out.push(`${2n ** 62n} ${2n ** 63n} ${2n ** 64n} ${(2n ** 61n) * 2n} ${(-(2n ** 61n)) * 2n}`);
out.push(`${BigInt(4611686018427387903)} ${BigInt(4611686018427387904)} ${BigInt(-4611686018427387904)} ${BigInt(2 ** 62)} ${BigInt(2 ** 64)} ${BigInt(-(2 ** 63))} ${BigInt(1e21)}`);
out.push(`${BigInt("4611686018427387903")} ${BigInt("4611686018427387904")} ${BigInt("-4611686018427387904")} ${BigInt("-4611686018427387905")} ${BigInt("0x3fffffffffffffff")} ${BigInt("0x4000000000000000")} ${BigInt("  12  ")} ${BigInt("")}`);
const m = new Map<bigint, string>([[10n, "ten"], [2n ** 70n, "big"]]);
out.push(`${m.get(5n + 5n)} ${m.get(2n ** 70n)} ${m.get(2n ** 70n - 1n + 1n)} ${m.has(10n)}`);
const s = new Set<bigint>([1n, 1n, 2n ** 70n, 2n ** 70n, 4611686018427387904n, 4611686018427387903n + 1n]);
out.push(`size=${s.size}`);
const u: unknown = 4611686018427387904n;
const w: unknown = 12n;
out.push(`${typeof u} ${typeof w} ${u === 4611686018427387904n} ${w === 12n} ${w === 13n}`);
function tripled(x: bigint | string): string {
  if (typeof x === "bigint") return `${x * 3n}`;
  return x;
}
out.push(tripled(5n), tripled("s"), tripled(2n ** 70n), tripled(-4611686018427387904n));
const arr: bigint[] = [3n, -1n, 2n ** 65n, 0n];
out.push(arr.map((v) => v * 2n).join(","), String(arr.includes(-1n)), String(arr.indexOf(2n ** 65n)));
out.push(JSON.stringify({ a: 1 }), String(arr.length));
console.log(out.join("\n"));
