"use strict";
var Usage = ((Usage2) => {
  Usage2[(Usage2["READ"] = 1)] = "READ";
  Usage2[(Usage2["WRITE"] = 2)] = "WRITE";
  Usage2[(Usage2["BOTH"] = Usage2.READ | Usage2.WRITE)] = "BOTH";
  return Usage2;
})(Usage || {});

var Mode = ((Mode2) => {
  Mode2["FAST"] = "fast";
  Mode2["SAFE"] = "safe";
  return Mode2;
})(Mode || {});

const table = {
  normal: 10,
  add: 20,
  multiply: 30,
};

export function lookupMode(m) {
  return table[m] || 0;
}

export class Holder {
  constructor(label) {
    this.label = label;
    this.ref = { v: 42 };
  }
  hasRef() {
    return !!this.ref;
  }
  destroy() {
    this.ref = null;
  }
}

export { Usage, Mode };
