import { strictEqual } from "node:assert";

function wideOrWord(value: bigint): bigint {
  if (value >> 128n !== 0n) return value * value;
  return BigInt.asUintN(64, value);
}

function bounded(input: bigint): bigint {
  return wideOrWord(BigInt.asUintN(64, input));
}

function throwingProducer(input: bigint): bigint {
  const result = 0n / BigInt.asIntN(64, input);
  if (result !== 0n) return 1n << 200n;
  return 5n;
}

const boundedCalls = [bounded];
const genericCalls = [wideOrWord];
for (const input of [0n, 1n, -1n, 1n << 63n, (1n << 128n) - 1n, 1n << 300n, -(1n << 211n)]) {
  strictEqual(boundedCalls[0]!(input), BigInt.asUintN(64, input));
  strictEqual(genericCalls[0]!(input), input < 0n || input >= (1n << 128n)
    ? input * input : BigInt.asUintN(64, input));
}
let effects = 0;
function observed(input: bigint): bigint { effects++; return input; }
strictEqual(throwingProducer(observed(3n)), 5n);
let caught = false;
try { throwingProducer(observed(0n)); }
catch (error) { strictEqual(error instanceof RangeError, true); caught = true; }
strictEqual(caught, true);
strictEqual(throwingProducer(observed(-1n)), 5n);
strictEqual(effects, 3);
let changing = 1n;
for (let i = 0; i < 5; i++) {
  const expected = changing >= (1n << 128n) ? changing * changing : BigInt.asUintN(64, changing);
  strictEqual(genericCalls[0]!(changing), expected);
  changing <<= 64n;
}
console.log("bigint range branches", effects);
