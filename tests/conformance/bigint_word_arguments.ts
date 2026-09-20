import { strictEqual } from "node:assert";

let calls = 0;
function lowWord(value: bigint): bigint {
  calls++;
  return BigInt.asUintN(64, value);
}

function lowEqual(a: bigint, b: bigint): boolean {
  calls++;
  return BigInt.asUintN(64, a) === BigInt.asUintN(64, b);
}

function divideWords(a: bigint, b: bigint): bigint {
  calls++;
  return BigInt.asUintN(64, BigInt.asUintN(64, a) / BigInt.asUintN(64, b));
}

function partial(low: bigint, whole: bigint): bigint {
  calls++;
  return BigInt.asUintN(64, low) + whole;
}

function observed(value: bigint): bigint {
  calls++;
  return BigInt.asUintN(64, value) + value;
}

function captured(value: bigint): () => bigint {
  const low = BigInt.asUintN(64, value);
  return () => value + low;
}

function reassigned(value: bigint, replacement: bigint): bigint {
  const low = BigInt.asUintN(64, value);
  value = replacement;
  return low + BigInt.asUintN(64, value);
}

const width = Number(process.argv[2] ?? "211");
const huge = (1n << BigInt(width)) + 37n;
let constructed = 0n;
class Replaced {
  readonly value: bigint;
  constructor(value: bigint) {
    this.value = huge + 1n;
    const previous = this.value;
    this.value = BigInt.asUintN(64, value);
    constructed = previous + this.value;
  }
}
const replaced = new Replaced(-huge);
strictEqual(replaced.value, BigInt.asUintN(64, -huge));
strictEqual(constructed, huge + 1n + replaced.value);
const values = [0n, 1n, -1n, 1n << 63n, (1n << 64n) - 1n, 1n << 64n, huge, -huge];
const words = [lowWord];
const comparisons = [lowEqual];
const divisions = [divideWords];
const partials = [partial];
let caught = 0;
for (const a of values) {
  strictEqual(lowWord(a), BigInt.asUintN(64, a));
  strictEqual(observed(a), BigInt.asUintN(64, a) + a);
  strictEqual(captured(a)(), BigInt.asUintN(64, a) + a);
  for (let i = 0; i < words.length; i++) {
    strictEqual(words[i]!(a), BigInt.asUintN(64, a));
    strictEqual(partials[i]!(a, huge), BigInt.asUintN(64, a) + huge);
  }
  for (const b of values) {
    strictEqual(lowEqual(a, b), BigInt.asUintN(64, a) === BigInt.asUintN(64, b));
    strictEqual(partial(a, b), BigInt.asUintN(64, a) + b);
    strictEqual(reassigned(a, b), BigInt.asUintN(64, a) + BigInt.asUintN(64, b));
    for (let i = 0; i < divisions.length; i++) {
      strictEqual(comparisons[i]!(a, b), BigInt.asUintN(64, a) === BigInt.asUintN(64, b));
      let threw = false;
      try {
        const result = divisions[i]!(a, b);
        strictEqual(result, BigInt.asUintN(64, a) / BigInt.asUintN(64, b));
      } catch (error) {
        strictEqual(error instanceof RangeError, true);
        threw = true;
        caught++;
      }
      strictEqual(threw, BigInt.asUintN(64, b) === 0n);
    }
  }
}
const before = calls;
lowWord(huge);
partial(huge, huge);
divideWords(huge, 3n);
strictEqual(calls - before, 3);
let discarded = false;
try { divideWords(huge, 0n); }
catch (error) { discarded = error instanceof RangeError; }
strictEqual(discarded, true);
strictEqual(calls - before, 4);
strictEqual(caught, 16);
console.log("bigint word arguments", values.length, caught, discarded);
