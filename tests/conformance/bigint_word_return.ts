import { strictEqual } from "node:assert";

let calls = 0;

function signedWord(value: bigint): bigint {
  calls++;
  return BigInt.asIntN(64, value);
}

function unsignedWord(value: bigint): bigint {
  calls++;
  return BigInt.asUintN(64, value);
}

function checkedWord(value: bigint, divisor: bigint): bigint {
  calls++;
  return BigInt.asIntN(64, value / divisor);
}

function mixedWord(value: bigint, signed: boolean): bigint {
  calls++;
  if (signed) return BigInt.asIntN(64, value);
  return BigInt.asUintN(64, value);
}

function identity(value: bigint): bigint {
  calls++;
  return value;
}

const width = Number(process.argv[2] ?? "211");
const huge = (1n << BigInt(width)) + 37n;
const values = [
  0n, 1n, -1n,
  (1n << 63n) - 1n, 1n << 63n, -(1n << 63n), -(1n << 63n) - 1n,
  (1n << 64n) - 1n, 1n << 64n, -(1n << 64n), huge, -huge,
];
const functions: ((value: bigint) => bigint)[] = [signedWord, unsignedWord];

let dynamicSigned = width > 0;
for (const value of values) {
  const signed = BigInt.asIntN(64, value);
  const unsigned = BigInt.asUintN(64, value);
  strictEqual(signedWord(value), signed);
  strictEqual(unsignedWord(value), unsigned);
  strictEqual(BigInt.asIntN(64, signedWord(value) + unsignedWord(value)), BigInt.asIntN(64, signed + unsigned));
  strictEqual(mixedWord(value, true), signed);
  strictEqual(mixedWord(value, false), unsigned);
  strictEqual(mixedWord(value, dynamicSigned), dynamicSigned ? signed : unsigned);
  dynamicSigned = !dynamicSigned;
  strictEqual(identity(value), value);
  for (let i = 0; i < functions.length; i++) {
    strictEqual(functions[i]!(value), i === 0 ? signed : unsigned);
  }
}

class SignedSource {
  word(value: bigint): bigint {
    calls++;
    return BigInt.asIntN(64, value);
  }
}

class UnsignedSource extends SignedSource {
  word(value: bigint): bigint {
    calls++;
    return BigInt.asUintN(64, value);
  }
}

const sources: SignedSource[] = [new SignedSource(), new UnsignedSource()];
for (let i = 0; i < sources.length; i++) {
  strictEqual(sources[i]!.word(-huge), i === 0 ? BigInt.asIntN(64, -huge) : BigInt.asUintN(64, -huge));
}

let finalised = 0;
for (const divisor of [0n, 1n, -1n, 7n, huge]) {
  let result = huge;
  let caught = false;
  try {
    if (divisor < 0n) result = checkedWord(-huge, divisor);
    else result = checkedWord(huge, divisor);
  } catch (error) {
    strictEqual(error instanceof RangeError, true);
    caught = true;
  } finally {
    finalised++;
  }
  strictEqual(caught, divisor === 0n);
  strictEqual(result, divisor === 0n ? huge : BigInt.asIntN(64, (divisor < 0n ? -huge : huge) / divisor));
}
strictEqual(finalised, 5);

const before = calls;
signedWord(huge);
unsignedWord(-huge);
checkedWord(huge, 3n);
strictEqual(calls - before, 3);
let discardedThrow = false;
try { checkedWord(huge, 0n); }
catch (error) { discardedThrow = error instanceof RangeError; }
strictEqual(discardedThrow, true);
strictEqual(calls - before, 4);

function capturedWord(value: bigint): () => bigint {
  return () => BigInt.asUintN(64, value);
}

strictEqual(capturedWord(-huge)(), BigInt.asUintN(64, -huge));
console.log("bigint word returns", values.length, finalised, discardedThrow);
