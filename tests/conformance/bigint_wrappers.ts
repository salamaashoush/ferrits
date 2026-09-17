import { strictEqual } from "node:assert";

let reads = 0;
function read(value: number): number {
  reads++;
  if (value < 0) throw new RangeError("negative value");
  return Math.imul(value, 1664525) >>> 0;
}
function word(value: number): bigint { return BigInt(read(value)); }
function product(a: number, b: number): bigint {
  return BigInt.asUintN(64, word(a) * word(b));
}
function identity(value: bigint): bigint { return value; }
function relay(value: bigint): bigint { return identity(value); }

class Source {
  value = 1;
  next(): number { return this.value++; }
  nextWord(): bigint { return BigInt(this.next()); }
}

const source = new Source();
let sum = 0n;
for (let i = 0; i < 1000; i++) {
  sum = BigInt.asUintN(64, sum + product(i, i + 1));
  sum = BigInt.asUintN(64, sum + source.nextWord());
}
strictEqual(reads, 2000);
strictEqual(source.value, 1001);
console.log(sum);
try {
  product(-1, 7);
  throw new Error("missing failure");
} catch (error) {
  strictEqual(error instanceof RangeError, true);
}
strictEqual(reads, 2001);
try {
  product(7, -1);
  throw new Error("missing failure");
} catch (error) {
  strictEqual(error instanceof RangeError, true);
}
strictEqual(reads, 2003);
console.log(relay((1n << 200n) + 7n), relay(-(1n << 200n) - 7n), reads);
