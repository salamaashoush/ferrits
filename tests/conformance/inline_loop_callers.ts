import { strictEqual } from "node:assert";

class Accumulator {
  value: bigint;
  constructor(seed: bigint) { this.value = BigInt.asUintN(64, seed); }
  append(input: bigint): void {
    for (let shift = 0n; shift < 32n; shift += 8n) {
      this.value = BigInt.asUintN(64, (this.value ^ ((input >> shift) & 255n)) * 37n);
    }
  }
}

function digest(count: number, seed: bigint): bigint {
  const state = new Accumulator(seed);
  for (let i = 0; i < count; i++) state.append(BigInt(i >>> 0));
  return state.value;
}

function oracle(count: number, seed: bigint): bigint {
  let result = BigInt.asUintN(64, seed);
  for (let i = 0; i < count; i++) {
    const value = BigInt(i >>> 0);
    result = BigInt.asUintN(64, (result ^ (value & 255n)) * 37n);
    result = BigInt.asUintN(64, (result ^ ((value >> 8n) & 255n)) * 37n);
    result = BigInt.asUintN(64, (result ^ ((value >> 16n) & 255n)) * 37n);
    result = BigInt.asUintN(64, (result ^ ((value >> 24n) & 255n)) * 37n);
  }
  return result;
}

const count = Number(process.argv[2] ?? "257");
strictEqual(digest(count, 1n), oracle(count, 1n));
strictEqual(digest(count, 2n), oracle(count, 2n));
strictEqual(digest(count, -3n), oracle(count, -3n));
strictEqual(digest(count, 4n), oracle(count, 4n));
strictEqual(digest(count, 1n << 150n), oracle(count, 1n << 150n));
strictEqual(digest(count, 6n), oracle(count, 6n));
strictEqual(digest(count, -7n), oracle(count, -7n));
strictEqual(digest(count, 8n), oracle(count, 8n));
console.log("inlined loop callers");
