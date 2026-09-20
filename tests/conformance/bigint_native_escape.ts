import { strictEqual } from "node:assert";

class Box { value = 0n; }

function product(a: bigint, b: bigint): bigint {
  return BigInt.asUintN(32, a) * BigInt.asUintN(32, b);
}
function difference(a: bigint, b: bigint): bigint {
  return BigInt.asIntN(64, a) - BigInt.asIntN(64, b);
}
function quotient(a: bigint, b: bigint): bigint {
  return BigInt.asIntN(64, a) / BigInt.asIntN(64, b);
}
function remainder(a: bigint, b: bigint): bigint {
  return BigInt.asIntN(64, a) % BigInt.asIntN(64, b);
}
function wideProduct(a: bigint, b: bigint): bigint { return a * b; }
function consume(a: bigint, b: bigint, box: Box): string {
  const value = BigInt.asUintN(32, a) * BigInt.asUintN(32, b);
  box.value = value;
  return value.toString();
}

const products = [product];
const differences = [difference];
const quotients = [quotient];
const remainders = [remainder];
const wideProducts = [wideProduct];
const consumers = [consume];
const box = new Box();
const huge = 1n << 300n;
const values = [0n, 1n, -1n, -(1n << 63n), (1n << 63n) - 1n, huge + 7n, -huge - 19n];
let checks = 0;
for (const a of values) {
  for (const b of values) {
    const expectedProduct = BigInt.asUintN(32, a) * BigInt.asUintN(32, b);
    strictEqual(products[0]!(a, b), expectedProduct);
    strictEqual(differences[0]!(a, b), BigInt.asIntN(64, a) - BigInt.asIntN(64, b));
    strictEqual(consumers[0]!(a, b, box), expectedProduct.toString());
    strictEqual(box.value, expectedProduct);
    strictEqual(wideProducts[0]!(a, b), a * b);
    const divisor = BigInt.asIntN(64, b);
    if (divisor !== 0n) {
      strictEqual(quotients[0]!(a, b), BigInt.asIntN(64, a) / divisor);
      strictEqual(remainders[0]!(a, b), BigInt.asIntN(64, a) % divisor);
    } else {
      let div = false;
      let rem = false;
      try { quotients[0]!(a, b); } catch (error) { div = error instanceof RangeError; }
      try { remainders[0]!(a, b); } catch (error) { rem = error instanceof RangeError; }
      strictEqual(div && rem, true);
    }
    checks++;
  }
}
strictEqual(quotients[0]!(-(1n << 63n), -1n), 1n << 63n);
strictEqual(remainders[0]!(-(1n << 63n), -1n), 0n);
strictEqual(differences[0]!((1n << 63n) - 1n, -(1n << 63n)), (1n << 64n) - 1n);
strictEqual(wideProducts[0]!(huge, huge), 1n << 600n);
console.log("native BigInt escape verification passed", checks);
