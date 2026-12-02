export function runBatch58() {
  const out = [];

  // 1. Carried dict alias through conditional/logical initializer
  const a = {};
  const b = {};
  const chosen = true ? a : b;
  chosen["hello"] = 42;
  chosen["world"] = 99;
  out.push("alias:" + a["hello"] + "," + chosen["world"]);

  // 2. Uninitialized `let k;` assigned by `for (k in obj)` on object, dict, and array
  let k;
  const obj = { first: 1, second: 2 };
  const keys = [];
  for (k in obj) {
    keys.push(k);
  }
  out.push("forin-obj:" + keys.join(","));

  let dk;
  const dkeys = [];
  for (dk in chosen) {
    dkeys.push(dk);
  }
  out.push("forin-dict:" + dkeys.join(","));

  let ak;
  const akeys = [];
  const arr = ["x", "y", "z"];
  for (ak in arr) {
    akeys.push(ak);
  }
  out.push("forin-arr:" + akeys.join(","));

  // 3. Array.prototype.reduce with `{}` dictionary accumulator
  const pairs = [
    { key: "alpha", val: 10 },
    { key: "beta", val: 20 },
  ];
  const indexed = pairs.reduce((acc, item) => {
    acc[item.key] = item.val;
    return acc;
  }, {});
  out.push("reduce:" + indexed["alpha"] + "," + indexed["beta"]);

  // 4. Dynamic string indexing on a JS class instance
  class Registry {
    constructor() {
      this.count = 0;
    }
    register(name, value) {
      if (!this[name]) {
        this[name] = value;
        this.count += 1;
      }
    }
    lookup(name) {
      return this[name];
    }
  }
  const reg = new Registry();
  reg.register("foo", "bar");
  reg.register("foo", "ignored");
  reg.register("baz", 123);
  out.push("class:" + reg.count + "," + reg.lookup("foo") + "," + reg.lookup("baz"));

  return out;
}
