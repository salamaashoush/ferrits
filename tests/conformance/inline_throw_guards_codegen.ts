function checkedNumber(value: number): number {
  if (value < 0) throw new RangeError("negative number");
  return value + 0.5;
}

function checkedBigInt(value: bigint): bigint {
  if (value < 0n) throw new RangeError("negative bigint");
  return BigInt.asUintN(64, value + 1n);
}

function numberCaller(value: number): number { return checkedNumber(value); }
function bigintCaller(value: bigint): bigint { return checkedBigInt(BigInt.asUintN(63, value)); }

const numericFunctions = [numberCaller];
const bigintFunctions = [bigintCaller];
console.log(numericFunctions[0]!(2), bigintFunctions[0]!((1n << 250n) + 17n).toString());
try { checkedNumber(-1); } catch (error) { console.log(error instanceof RangeError); }
try { checkedBigInt(-1n); } catch (error) { console.log(error instanceof RangeError); }

class State { count = 0; }
class Receipt {
  value: number;
  constructor(state: State, value: number) {
    state.count++;
    this.value = value;
    if (value < 0) throw new Error("constructor guard");
  }
}
function receipt(state: State, value: number, fail: boolean): Receipt {
  const result = new Receipt(state, value);
  if (fail) throw result;
  return result;
}
const state = new State();
const first = receipt(state, 4, false);
const second = receipt(state, 4, false);
if (first === second) throw new Error("allocation identity collapsed");
let caught = 0;
for (let i = 0; i < 300; i++) {
  try { receipt(state, i, true); } catch (error) {
    if (!(error instanceof Receipt) || error.value !== i) throw new Error("throw ownership");
    caught++;
  }
}
try { receipt(state, -1, false); } catch (error) {
  if (!(error instanceof Error) || error.message !== "constructor guard") throw new Error("constructor unwind");
  caught++;
}
if (state.count !== 303 || caught !== 301 || first.value !== 4 || second.value !== 4) {
  throw new Error("constructor effects");
}
console.log("allocation ownership passed");
