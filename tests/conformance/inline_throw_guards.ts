import { strictEqual } from "node:assert";

function checkedNumber(value: number): number {
  if (value < 0) throw new RangeError("negative number");
  return value + 0.5;
}

function checkedBigInt(value: bigint): bigint {
  if (value < 0n) throw new RangeError("negative bigint");
  return BigInt.asUintN(64, value + 1n);
}

function numberCaller(value: number): number {
  return checkedNumber(value);
}

function bigintCaller(value: bigint): bigint {
  return checkedBigInt(BigInt.asUintN(63, value));
}

class Counter {
  calls = 0;
  trace = "";
}

class Token {
  id: number;
  constructor(counter: Counter, id: number) {
    counter.calls++;
    this.id = id;
    if (id === -9) throw new Error("constructor failure");
  }
}

function allocate(counter: Counter, id: number, fail: boolean): Token {
  const value = new Token(counter, id);
  if (fail) throw value;
  return value;
}

function guarded(counter: Counter, value: number): number {
  counter.calls++;
  return checkedNumber(value);
}

function nested(counter: Counter, value: number): number {
  const live = new Token(counter, 41);
  try {
    try {
      return guarded(counter, value) + live.id;
    } finally {
      counter.trace += "inner";
      strictEqual(live.id, 41);
    }
  } finally {
    counter.trace += ":outer";
    strictEqual(live.id, 41);
  }
}

const numericFunctions = [numberCaller];
const bigintFunctions = [bigintCaller];
strictEqual(numericFunctions[0]!(2), 2.5);
strictEqual(bigintFunctions[0]!((1n << 250n) + 17n), 18n);
const counter = new Counter();
const first = allocate(counter, 1, false);
const second = allocate(counter, 1, false);
strictEqual(first === second, false);
strictEqual(counter.calls, 2);
let caughtToken: Token | null = null;
try { allocate(counter, 7, true); } catch (error) {
  strictEqual(error instanceof Token, true);
  if (error instanceof Token) caughtToken = error;
}
strictEqual(caughtToken !== null, true);
if (caughtToken !== null) strictEqual(caughtToken.id, 7);
strictEqual(first.id, 1);
strictEqual(second.id, 1);
let constructorCaught = false;
try { allocate(counter, -9, false); } catch (error) {
  constructorCaught = error instanceof Error && error.message === "constructor failure";
}
strictEqual(constructorCaught, true);
strictEqual(counter.calls, 4);
strictEqual(nested(counter, 3), 44.5);
strictEqual(counter.trace, "inner:outer");
counter.trace = "";
let numberCaught = false;
try { nested(counter, -1); } catch (error) {
  numberCaught = error instanceof RangeError && error.message === "negative number";
}
strictEqual(numberCaught, true);
strictEqual(counter.trace, "inner:outer");
strictEqual(counter.calls, 8);
let bigCaught = false;
try { checkedBigInt(-1n); } catch (error) {
  bigCaught = error instanceof RangeError && error.message === "negative bigint";
}
strictEqual(bigCaught, true);
strictEqual(checkedBigInt((1n << 200n) + 23n), 24n);
console.log("inline allocation and throw guards passed");
