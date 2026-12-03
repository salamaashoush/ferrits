export class Item {
  constructor() {
    this.label = "item-ok";
  }
}

export class BaseNode {
  constructor(tag) {
    this.tag = tag;
  }
}

export class LeafA extends BaseNode {
  constructor(v) {
    super("A");
    this.aVal = v;
  }
}

export class LeafB extends BaseNode {
  constructor(v) {
    super("B");
    this.bVal = v;
  }
}

export function makeFromCtor(C) {
  return new C();
}

export function inferFromCallback(opts, val) {
  if (opts.onItem) opts.onItem(val);
  return val;
}

function sumX(arr) {
  let total = 0;
  for (let i = 0; i < arr.length; i++) {
    const it = arr[i];
    if (it) total += it.x;
  }
  return total;
}

export function convertArrays(items) {
  return sumX(items);
}

export function describeLeaf(leaf) {
  if (leaf instanceof LeafA) return `A:${leaf.aVal}`;
  return `B:${leaf.bVal}`;
}

export function downcastHelper(node) {
  return describeLeaf(node);
}

export function compoundOptMul(base, factor) {
  const out = base.slice();
  out[0] *= factor;
  return out[0];
}

export function unionRecordRead(rec, key) {
  return rec[key] ?? -1;
}

export function restAndSpreadUnknown(opts, extra) {
  const { skip, ...rest } = opts;
  const nums = [1];
  nums.push(...extra);
  return `${skip}:${Object.keys(rest).sort().join(",")}:${nums.join("-")}`;
}

export function cjsDefaultInterop(fn) {
  const resolved = fn.default || fn;
  return resolved(21);
}
