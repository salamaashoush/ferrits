import { strictEqual } from "node:assert";

function difference(a: bigint, b: bigint): bigint {
  return BigInt.asIntN(64, a - b);
}

function product(a: bigint, b: bigint): bigint {
  return BigInt.asIntN(64, a * b);
}

function total(a: bigint, b: bigint): bigint {
  return BigInt.asIntN(64, a + b);
}

class Pair {
  x: bigint;
  y: bigint;
  constructor(x: bigint, y: bigint) { this.x = x; this.y = y; }

  difference(other: Pair): Pair {
    return new Pair(difference(this.x, other.x), difference(this.y, other.y));
  }

  checksum(): bigint {
    return total(product(this.x, this.x), product(this.y, this.y));
  }
}

function nested(a: bigint, b: bigint): bigint {
  const source = new Pair(a, b);
  const changed = source.difference(new Pair(3n, -7n));
  return changed.checksum();
}

function escaped(a: bigint, b: bigint): Pair {
  return new Pair(a, b);
}

function aliased(a: bigint, b: bigint): bigint {
  const pair = new Pair(a, b);
  const alias = pair;
  alias.x = difference(alias.x, 9n);
  pair.y = total(alias.x, pair.y);
  return alias.checksum();
}

const inputs = [0n, 1n, -1n, (1n << 63n) - 1n, -(1n << 63n), (1n << 180n) + 11n, -(1n << 211n) - 13n];
const functions: ((a: bigint, b: bigint) => bigint)[] = [nested];
for (const a of inputs) {
  for (const b of inputs) {
    const x = BigInt.asIntN(64, a - 3n);
    const y = BigInt.asIntN(64, b + 7n);
    strictEqual(nested(a, b), BigInt.asIntN(64, x * x + y * y));
    for (let i = 0; i < functions.length; i++) {
      strictEqual(functions[i]!(a, b), BigInt.asIntN(64, x * x + y * y));
    }
    const aliasX = BigInt.asIntN(64, a - 9n);
    const aliasY = BigInt.asIntN(64, aliasX + b);
    strictEqual(aliased(a, b), BigInt.asIntN(64, aliasX * aliasX + aliasY * aliasY));
  }
}

const kept = escaped((1n << 190n) + 17n, -(1n << 200n) - 19n);
const keptAlias = kept;
keptAlias.x += 1n << 220n;
strictEqual(kept.x, (1n << 220n) + (1n << 190n) + 17n);
strictEqual(keptAlias.y, -(1n << 200n) - 19n);

function quotient(a: bigint, b: bigint): bigint { return a / b; }
function relay(a: bigint, b: bigint): bigint { return quotient(a, b); }

let evaluations = 0;
function observed(value: bigint): bigint {
  evaluations++;
  return value;
}

function caught(a: bigint, b: bigint): bigint {
  const pair = new Pair(a, b);
  const alias = pair;
  try {
    alias.x = relay(observed(pair.x), observed(pair.y));
  } catch (error) {
    strictEqual(error instanceof RangeError, true);
    strictEqual(alias.x, a);
    alias.y = 23n;
  }
  return pair.x + pair.y;
}

strictEqual(caught(1n << 200n, 0n), (1n << 200n) + 23n);
strictEqual(evaluations, 2);
strictEqual(caught(-(1n << 200n), 3n), -(1n << 200n) / 3n + 3n);
strictEqual(evaluations, 4);

function recursive(count: number, value: bigint): bigint {
  if (count === 0) return value;
  return recursive(count - 1, value + 1n);
}

strictEqual(recursive(12, 1n << 200n), (1n << 200n) + 12n);
console.log("nested bigint calls", inputs.length * inputs.length, evaluations);
