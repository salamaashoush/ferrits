"use strict";

const negSum = (a, b) => -a + ~b;

export function runMath(x, y) {
  return negSum(x, y);
}

const cache = Object.create(null);

export function cacheSet(k, v) {
  cache[k] = v;
}

export function cacheClear(k) {
  cache[k] = null;
}

export function cacheGet(k) {
  return cache[k] ?? "none";
}

export function extractDesc(desc) {
  let { flags, groups, resources } = desc;
  if (flags === undefined) {
    flags = 0;
  }
  flags |= 4;
  return `${flags}:${groups ?? "-"}:${resources ?? "-"}`;
}

export class Dispatcher {
  constructor() {
    this.log = [];
  }
  add(a, b, c = 10) {
    this.log.push(`add:${a + b + c}`);
  }
  join(prefix, ...rest) {
    this.log.push(`${prefix}:${rest.join(",")}`);
  }
  run(action, data) {
    this[action](...data);
  }
}
