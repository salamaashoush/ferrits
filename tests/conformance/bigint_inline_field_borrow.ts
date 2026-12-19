import { strictEqual } from "node:assert";

class Frozen {
  readonly value: bigint;
  constructor(value: bigint) { this.value = value; }
}

function frozenRead(value: Frozen, callback: () => void): bigint {
  const first = value;
  const alias = first;
  const before = alias.value;
  callback();
  return before + alias.value;
}

const width = Number(process.argv[2] ?? "211");
const huge = (1n << BigInt(width)) + 37n;
let current = new Frozen(huge);
const frozenCbs: (() => void)[] = [() => {}, () => { current = new Frozen(-huge); }];
strictEqual(frozenRead(current, frozenCbs[width & 1]!), huge * 2n);
strictEqual(current.value, -huge);
strictEqual(frozenRead(current, frozenCbs[(width + 1) & 1]!), -huge * 2n);

class Mutable {
  value: bigint;
  constructor(value: bigint) { this.value = value; }
  replace(value: bigint): void { this.value = value; }
}

function mutableRead(value: Mutable, callback: () => void): bigint {
  const alias = value;
  const before = alias.value;
  callback();
  return before + alias.value;
}

const mutable = new Mutable(huge);
const mutableCbs: (() => void)[] = [() => {}, () => { mutable.replace(-huge + 5n); }];
strictEqual(mutableRead(mutable, mutableCbs[width & 1]!), 5n);
strictEqual(mutable.value, -huge + 5n);

function reassignedAlias(value: Frozen, callback: () => void): bigint {
  let alias = value;
  const original = alias.value;
  alias = new Frozen(-huge);
  const replacement = alias.value;
  alias = new Frozen(19n);
  callback();
  return original + replacement + alias.value;
}

strictEqual(reassignedAlias(new Frozen(huge), () => {}), 19n);

function capturedAlias(value: Frozen, callback: () => void): bigint {
  let alias = value;
  const before = alias.value;
  function replace(): void { alias = new Frozen(29n); }
  replace();
  callback();
  return before + alias.value;
}

strictEqual(capturedAlias(new Frozen(huge), () => {}), huge + 29n);

function escapedField(value: Frozen): bigint {
  const alias = value;
  return alias.value;
}

let retained = escapedField(current);
current = new Frozen(31n);
strictEqual(retained, -huge);
retained = escapedField(current);
strictEqual(retained, 31n);

function delegated(value: Mutable, replacement: bigint): bigint {
  const first = value;
  const alias = first;
  const before = alias.value;
  alias.replace(replacement);
  return before + value.value;
}

strictEqual(delegated(mutable, huge), 5n);
strictEqual(mutable.value, huge);
console.log("inline field borrows", retained, mutable.value === huge);
