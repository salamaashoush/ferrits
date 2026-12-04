"use strict";

export class AlphaItem {
  kind = "alpha";
  constructor(v) {
    this.value = v;
  }
}

export class BetaItem {
  kind = "beta";
  constructor(v, extra) {
    this.value = v;
    this.extra = extra;
  }
}

export const alphaBetaHandler = {
  name: "ab",
  run(item, out) {
    if (item.kind === "alpha") {
      out.push(item.value);
      return true;
    }
    out.push(item.value + item.extra);
    return true;
  },
};

export const handlers = Object.create(null);
export function registerHandler(key, handler) {
  handlers[key] = handler;
}
registerHandler("alpha", alphaBetaHandler);
registerHandler("beta", { ...alphaBetaHandler, name: "beta" });

export class Widget {
  constructor(label) {
    this.label = label;
    this.child = new AlphaItem(10);
    this.flag = undefined;
  }
  describe() {
    return `W:${this.label}:${this.child?.value ?? -1}`;
  }
}

Object.assign(Widget.prototype, {
  mixinTag(prefix) {
    return `${prefix}:${this.label}`;
  },
});

export class SubWidget extends Widget {
  constructor(label) {
    super(label);
    this.child = new BetaItem(20, 5);
  }
}

export function runWithOptionalCalls(items) {
  const out = [];
  for (let i = 0; i < items.length; i++) {
    const it = items[i];
    const r = it.init?.(i);
    out.push(r === undefined ? "skip" : String(r));
  }
  return out.join(",");
}

export function toRgbaTuple(src) {
  return src;
}

export function readUninitializedAny(set) {
  let constants;
  const a = typeof constants;
  if (set) {
    constants = { k: 42 };
  }
  return `${a}:${constants ? constants.k : "empty"}`;
}

export function clearWidgetChild(w) {
  w.child = null;
  return w.describe();
}

export function checkNullableBool(w) {
  return Boolean(w.flag && w.label.length > 0);
}

export function dispatchHandler(item, out) {
  const h = handlers[item.kind];
  return h.run(item, out);
}

export function replaceTemplate(input) {
  return input.replace(/\{\{(.*?)\}\}/g, (_m, k) => `[${k}]`);
}

export function chainedAsync(target) {
  return target.fetchVal().then((v) => v + 1);
}
