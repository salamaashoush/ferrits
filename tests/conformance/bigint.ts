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

// `BigInt(x)`, which is three conversions under one name. A string is the one
// node parses, and its rules are not a literal's: trimmed first, zero for one
// with nothing in it, no `_` separator, and a sign only in front of decimal
// digits.
const forms: string[] = [
  "",
  "  ",
  " 12 ",
  "0x1f",
  "0b101",
  "0o17",
  "1_0",
  "-5",
  "+5",
  "12.0",
  "1e3",
  "\n7\t",
  "-0x10",
];
for (const f of forms) {
  try {
    console.log(JSON.stringify(f), "->", BigInt(f));
  } catch (e) {
    console.log(JSON.stringify(f), "->", (e as Error).name);
  }
}
console.log(BigInt(true), BigInt(false), BigInt(42), BigInt(2 ** 64), BigInt(9n));
console.log(BigInt("123456789012345678901234567890") / 3n);

// The digits in a base the call names, which is one divide per digit rather
// than the nine-at-a-time the decimal path does: nine is a fact about ten and
// a `uint32_t`.
console.log((2n ** 64n).toString(16), (255n).toString(2), (255n).toString());
console.log((-255n).toString(16), (0n).toString(36), (12345678901234567890n).toString(36));
for (const bad of [1, 37]) {
  try {
    (5n).toString(bad);
  } catch (e) {
    console.log(bad, (e as Error).name);
  }
}

// `toString` in a radix, which divides by the largest power of it that fits a
// limb and writes that many digits a turn: the same loop base ten goes
// through, and the only thing the radix decides is how big a group is.
for (const v of [0n, 1n, -1n, 255n, 4294967296n, 18446744073709551616n,
                 -1234567890123456789012345678901234567890n]) {
  console.log(v.toString(), v.toString(2), v.toString(8), v.toString(16),
    v.toString(36), v.toString(3), v.valueOf());
}
try {
  console.log((5n).toString(37));
} catch (e) {
  console.log("radix 37", (e as Error).name + ": " + (e as Error).message);
}

// A `boolean` is one machine bit here and has no wrapper object, so both of
// these are the value itself rather than a lookup.
console.log(true.toString(), false.toString(), true.valueOf(), false.valueOf());

// `BigInt` takes four types, and a string is read as digits rather than
// through a double: the value below is past 2^53 and the double route would
// round it. Its grammar is not a literal's either, which is why `1_0` is a
// `SyntaxError` here and ten in `1_0n`.
console.log(BigInt("9007199254740993"), BigInt("  12  "), BigInt(""), BigInt("0x1f"),
  BigInt("0o17"), BigInt("0b101"), BigInt("-5"), BigInt(true), BigInt(false), BigInt(7n));
for (const text of ["1_0", "1.5", "abc", "12abc", "-0x10"]) {
  try {
    console.log(text, BigInt(text));
  } catch (e) {
    console.log(text, (e as Error).name + ": " + (e as Error).message);
  }
}

// `x op= y` is `x = x op y`, and every operator the binary form has belongs
// here: these were refused as undefined for two `bigint`s, and the one that
// was not emitted a numeric `add` over two pointers.
let acc = 10n;
acc += 5n;
acc -= 3n;
acc *= 7n;
acc /= 2n;
acc %= 11n;
acc **= 3n;
acc &= 0xffn;
acc |= 0x100n;
acc ^= 0x0fn;
acc <<= 4n;
acc >>= 2n;
console.log(acc);
const cells: bigint[] = [1n, 2n];
cells[0]! += 5n;
console.log(cells[0], cells[1]);

// A divisor of more than one limb, which is the shape that used to go through
// a loop over every bit of the dividend and now goes through Knuth's algorithm
// D. The check is the identity every quotient and remainder satisfy.
let wrong = 0;
let hash = 0n;
let wide = 1n;
for (let i = 0; i < 200; i++) {
  wide = wide * 1000003n + 7919n;
  const divisor = 987654321987654321n + BigInt(i) * 4294967311n;
  const q = wide / divisor;
  const r = wide % divisor;
  if (q * divisor + r !== wide) wrong++;
  hash = (hash + q * 31n + r) % 1000000000000000003n;
}
console.log("division", wrong, hash);
