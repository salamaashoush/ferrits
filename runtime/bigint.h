// `bigint`: an integer of no fixed width.
//
// Sign and magnitude, with the magnitude a little-endian array of 32-bit
// limbs and no leading zero limb, so a value has exactly one representation
// and a comparison can stop at the lengths. Products of two limbs fit a
// `uint64_t`, which is what makes 32 the limb width rather than 64: a 64-bit
// limb would need a 128-bit product and that is not standard C.
//
// A value that fits sixty-two bits is not on the heap at all: it is the word
// `(v << 1) | 1`, which no pointer to a heap value is, and every operation
// takes two such words in the machine's 128-bit arithmetic before it reaches
// the limbs. `bigint.c` has the rules, and the one that matters outside it:
// a `TsBigInt *` may be that word, so nothing but `bigint.c` reads through
// one, and a sum that would tag the low bits of one asks `ts_bigint_heap`
// for the heap form first.
//
// A `bigint` is not a `number` at any size and JavaScript refuses to mix them:
// `1n + 1` is a `TypeError` rather than 2. Here it is a compile error naming
// the two types, which is the same refusal one stage earlier.
#ifndef TS_BIGINT_H
#define TS_BIGINT_H

#include "rt.h"

#define TS_BIG_INLINE 4

typedef struct TsBigInt {
  int32_t rc;
  int32_t kind;
  // -1, 0 or 1. Zero has no limbs, so the sign is the only thing that says it
  // is zero and `-0n` is `0n`.
  int32_t sign;
  int32_t nlimbs;
  // What `limbs` was allocated at, which is not `nlimbs`: a computed magnitude
  // is allocated for its worst case and then trimmed of its leading zeros, and
  // the release has to give back what was taken rather than what is left.
  // `--stats` is the gate that reads this, and a value trimmed by one limb
  // leaked four bytes a turn there without it.
  int32_t alloc;
  // The limbs of a small value, in the header rather than behind it.
  //
  // Four of them is a hundred and twenty-eight bits, which covers everything a
  // program writes and every intermediate one produces: a product of two
  // sixty-four bit values is four limbs before it is trimmed. It costs sixteen
  // bytes on a header that was twenty-four and saves an allocation and a free
  // on every value, which `benchmarks/micro/bigint64.ts` measured at
  // eighty-three per cent of its time once the division stopped dominating.
  uint32_t small[TS_BIG_INLINE];
  // `small` where `alloc` fits it, and a block of its own where it does not.
  uint32_t *limbs;
} TsBigInt;

void ts_bigint_dup(TsBigInt *b);
void ts_bigint_drop(TsBigInt *b);
TsBigInt *ts_bigint_heap(TsBigInt *b);
void ts_share_bigint(TsBigInt *b);
// The element operations of a `bigint[]` and the key operations of a
// `Map<bigint, V>`, which a table compares by value through.
extern const TsElemOps ts_elem_bigint;

// A literal, as the digits the source wrote. The parse happens once per
// literal at run time rather than being folded into limbs by the emitter,
// because the emitter has no arbitrary-precision arithmetic of its own and a
// second implementation of one is what that would be.
TsBigInt *ts_bigint_parse(TsString *s);
// `BigInt("...")`, whose grammar is not a literal's: whitespace is trimmed,
// nothing but whitespace is zero, and `_` is not a separator here.
TsBigInt *ts_bigint_from_str(TsString *s);
// The same parse behind a slot the emitter declares per literal, so the answer
// is built once however many times the literal is evaluated.
TsBigInt *ts_bigint_literal(TsBigInt **slot, TsString *digits);
TsBigInt *ts_bigint_from_i64(int64_t v);
TsBigInt *ts_bigint_from_i128_words(int64_t low, int64_t high);
// The same bits unsigned, which is what a `BigUint64Array` reads.
TsBigInt *ts_bigint_from_u64(int64_t v);
// `BigInt(x)`, which refuses a number that is not an integer.
TsBigInt *ts_bigint_from_f64(double v);
// The Node-API pair, which states a magnitude as 64-bit words and the sign
// beside them. `runtime/napi.c` is the only caller and the conversion is here
// because the limbs are.
TsBigInt *tsi_bigint_from_words(int32_t negative, int64_t nwords,
                                const uint64_t *words);
void tsi_bigint_words(const TsBigInt *b, int32_t *negative, int64_t *nwords,
                      uint64_t *out);
TsString *ts_bigint_to_str(TsBigInt *b);
// The same in a radix a program named, which is `toString`'s argument.
TsString *ts_bigint_to_radix(TsBigInt *b, double radix);
TsString *ts_bigint_inspect(TsBigInt *b);
double ts_bigint_to_f64(TsBigInt *b);
// The low 64 bits, two's complement, which is what a `BigInt64Array` stores
// and what `DataView.setBigInt64` writes.
int64_t ts_bigint_to_i64_wrap(TsBigInt *b);
int64_t ts_bigint_word(TsBigInt *b, int64_t index);

TsBigInt *ts_bigint_add(TsBigInt *a, TsBigInt *b);
TsBigInt *ts_bigint_sub(TsBigInt *a, TsBigInt *b);
TsBigInt *ts_bigint_mul(TsBigInt *a, TsBigInt *b);
// Truncating toward zero, and the remainder takes the sign of the dividend,
// which is what `%` does for numbers here too. Dividing by zero is a
// `RangeError`.
TsBigInt *ts_bigint_div(TsBigInt *a, TsBigInt *b);
TsBigInt *ts_bigint_rem(TsBigInt *a, TsBigInt *b);
// A negative exponent is a `RangeError`, there being no fractions. The
// message is node's, which calls it "Exponent must be positive".
TsBigInt *ts_bigint_pow(TsBigInt *a, TsBigInt *b);
TsBigInt *ts_bigint_neg(TsBigInt *a);

// -1, 0 or 1, which every comparison operator is a test of.
int32_t ts_bigint_cmp(TsBigInt *a, TsBigInt *b);
// -1, 0, 1, or 2 when `b` is NaN; compares an arbitrary-precision bigint with
// an IEEE-754 double without rounding either operand.
int32_t ts_bigint_cmp_f64(TsBigInt *a, double b);

// The hash of a value, which two equal bigints share whatever they cost to
// allocate.
uint32_t tsi_bigint_hash(const TsBigInt *b);

// The bitwise operations, which read both sides as two's complement of
// unbounded width: `-1n` is all ones, so `-1n & 5n` is `5n`.
TsBigInt *ts_bigint_and(TsBigInt *a, TsBigInt *b);
TsBigInt *ts_bigint_or(TsBigInt *a, TsBigInt *b);
TsBigInt *ts_bigint_xor(TsBigInt *a, TsBigInt *b);
TsBigInt *ts_bigint_not(TsBigInt *a);
TsBigInt *ts_bigint_shl(TsBigInt *a, TsBigInt *b);
// Arithmetic, so a negative value shifts toward -1 rather than toward zero.
TsBigInt *ts_bigint_shr(TsBigInt *a, TsBigInt *b);

// `BigInt.asIntN` and `BigInt.asUintN`, which are what a fixed-width store
// needs and the only place a `bigint` has a width at all.
TsBigInt *ts_bigint_as_int_n(double bits, TsBigInt *a);
TsBigInt *ts_bigint_as_uint_n(double bits, TsBigInt *a);

#endif
