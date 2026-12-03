export function optionalGlobalHook() {
  let ran = false;
  const res = globalThis.__UNDECLARED_TEST_HOOK__?.((ran = true));
  return ran ? "ran" : res;
}

export function freezeAndDefine() {
  const arr = Object.freeze([10, 20, 30]);
  const dict = {};
  Object.defineProperty(dict, "answer", { value: 42, enumerable: true });
  const fn = () => 7;
  Object.defineProperties(fn, {
    tag: { get: () => 99, enumerable: true },
  });
  return { frozen: arr, defined: dict.answer, props: fn() };
}

class Holder {
  constructor(name) {
    this._name = name;
  }
  destroy() {
    this._name = null;
  }
  describe() {
    return this._name === null ? "destroyed" : this._name;
  }
}

export function nullableHolderLifecycle() {
  const h = new Holder("active");
  const before = h.describe();
  h.destroy();
  const after = h.describe();
  return `${before}->${after}`;
}

export function literalWidening(mode, flag, t) {
  return `${mode}:${flag}:${t}`;
}

export function callLiteralWidening(s, n, b) {
  return literalWidening(s, n, b);
}

export function mutableNullLocal(items) {
  let found = null;
  let lastIdx = null;
  for (let i = 0; i < items.length; i++) {
    if (items[i].length > 2) {
      found = items[i];
      lastIdx = i;
    }
  }
  return `${found ?? "none"}:${lastIdx ?? -1}`;
}

export function attachProtoPlugin(ctor) {
  ctor.prototype.pluginHelper = function (x) {
    return this.value + x;
  };
  return "patched";
}
