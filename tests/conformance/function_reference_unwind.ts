import { strictEqual } from "node:assert";

function checked(value: number): number {
  if (value < 0) throw new RangeError("negative input");
  return value + 1;
}

function pure(value: number): number { return value + 2; }

let cleaned = 0;
function nested(callback: (value: number) => number, value: number): number {
  try { return callback(value); }
  finally { cleaned++; }
}

const functions = [checked, pure];
for (let i = 0; i < functions.length; i++) {
  for (const value of [-1, 5]) {
    let caught = false;
    try { strictEqual(nested(functions[i]!, value), value + i + 1); }
    catch (error) {
      strictEqual(error instanceof RangeError, true);
      caught = true;
    }
    strictEqual(caught, i === 0 && value < 0);
  }
}
strictEqual(cleaned, 4);

class Source {
  readonly offset: number;
  constructor(offset: number) { this.offset = offset; }
  read(value: number): number {
    if (value < 0) throw new RangeError("negative method input");
    return value + this.offset;
  }
}

const source = new Source(7);
const methods = [source.read.bind(source)];
let methodCaught = false;
try { nested(methods[0]!, -1); }
catch (error) { methodCaught = error instanceof RangeError; }
strictEqual(methodCaught, true);
strictEqual(nested(methods[0]!, 5), 12);
strictEqual(cleaned, 6);
console.log("function reference unwind", cleaned, methodCaught);
