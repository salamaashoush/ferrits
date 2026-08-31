// `bigint`: an integer of no fixed width.
//
// Sign and magnitude, with the magnitude little-endian 32-bit limbs and no
// leading zero, so a value has one representation and a comparison can stop at
// the lengths. Products of two limbs fit a `uint64_t`, which is what decides 32
// rather than 64: a 64-bit limb needs a 128-bit product and that is not
// standard C.
//
// Every operator is a call rather than an instruction, the value being a heap
// object with no register to add. `NEXT-ES2026.md` wants a machine word with an
// overflow check in front of that, which is a later change with its own gate:
// it needs the low bits of a pointer as a tag, the same trick a sum already
// plays, and every operation would grow a fast path before it.
//
// It is not a `number` at any size and JavaScript refuses to mix them: `1n + 1`
// is a `TypeError` there and a compile error naming both types here, which is
// the same refusal one stage earlier.

// Annotated, because tsc narrows a `bigint` literal to a literal type and
// then reads `a !== b` as a comparison of two types with no overlap. What is
// being tested is the operator rather than the inference.
const a: bigint = 123456789012345678901234567890n;
const b: bigint = 987654321098765432109876543210n;

console.log(a + b);
console.log(a - b);
console.log(a * b);
console.log(b / a, b % a);
console.log(2n ** 100n);

// Truncating toward zero, with the remainder taking the sign of the dividend,
// which is what `%` does for numbers here too and is not a modulus.
console.log(-7n / 2n, -7n % 2n, 7n / -2n, 7n % -2n);

// Two's complement of unbounded width, so `-1n` is all ones.
console.log(-1n & 5n, -8n | 3n, -8n ^ 3n, ~5n, ~-1n);
console.log(1n << 100n, -5n >> 1n, 5n >> 1n, 1n >> -4n);

const zeroish: bigint = -0n;
console.log(a < b, a > b, a === a, a !== b, a <= b, b >= a, 0n === zeroish);
console.log(typeof a, typeof 1);

// Every radix a literal can be written in, and the separator a numeric literal
// is allowed to carry.
console.log(0xffn, 0b1010n, 0o17n, 1_000_000n);

// The string form has no `n` and the inspector's does, which is the one place
// the two conversions differ.
console.log(`${a}`, String(10n), "x" + 10n);
console.log(10n, [1n, -2n, 0n]);

// The conversion, which refuses a number that is not an integer and takes one
// past what a machine word holds: every finite integral double is exact.
console.log(BigInt(42), BigInt(-1), BigInt(2 ** 64), BigInt(0));

// The two statics, which are the only place a `bigint` has a width at all.
// The bits argument comes first, which is node's order and not the one a
// reader guesses.
console.log(BigInt.asIntN(8, 255n), BigInt.asUintN(8, -1n));
console.log(BigInt.asIntN(64, 18446744073709551615n), BigInt.asUintN(64, -1n));
console.log(BigInt.asIntN(1, 1n), BigInt.asUintN(1, 1n), BigInt.asIntN(0, 5n));

// Held in a variable, an array and a parameter, and walked by a loop, which is
// where a counted value that nothing releases would show.
let total = 0n;
for (let i = 0n; i < 10n; i = i + 1n) {
  total = total + i * i;
}
console.log(total);

const list: bigint[] = [1n, 2n, 3n];
let sum = 0n;
for (const v of list) {
  sum = sum + v;
}
console.log(list.length, list[0], sum);

function twice(v: bigint): bigint {
  return v * 2n;
}
console.log(twice(21n), twice(-21n));

// What it refuses. Only that it threw is checked here: node and bun write
// three different messages for each of these, and what this compiler answers
// is node's, so the text is not something two engines can agree on. The
// wording is pinned against node in `runtime/bigint.c` instead.
try {
  BigInt(1.5);
  console.log("not an integer", "no throw");
} catch {
  console.log("not an integer", "threw");
}
const zero = 0n;
try {
  console.log(1n / zero);
} catch {
  console.log("divide by zero", "threw");
}
try {
  console.log(2n ** -1n);
} catch {
  console.log("negative exponent", "threw");
}
