import {
  AlphaItem,
  BetaItem,
  Widget,
  SubWidget,
  runWithOptionalCalls,
  toRgbaTuple,
  readUninitializedAny,
  clearWidgetChild,
  checkNullableBool,
  dispatchHandler,
  replaceTemplate,
  chainedAsync,
} from "./lib.mjs";

const w = new Widget("root");
const sw = new SubWidget("sub");
console.log("proto", w.mixinTag("p"), sw.mixinTag("q"));
console.log("covariant", w.describe(), sw.describe(), sw.child.value);

console.log("nullable_bool", checkNullableBool(w));
console.log("clear_child", clearWidgetChild(w));

console.log(
  "opt_calls",
  runWithOptionalCalls([
    { init: (i: number) => i + 10 },
    {},
    { init: (i: number) => i * 3 },
  ]),
);

const rgbaA = toRgbaTuple([1, 0.5, 0.25, 1]);
const rgbaB = toRgbaTuple(new Float32Array([0, 0.25, 0.5, 1]));
console.log("rgba", rgbaA.join(","), rgbaB.join(","));

console.log("uninit", readUninitializedAny(false), readUninitializedAny(true));

const out: number[] = [];
dispatchHandler(new AlphaItem(3), out);
dispatchHandler(new BetaItem(4, 9), out);
console.log("dispatch", out.join(","));

console.log("tpl", replaceTemplate("hi {{a}} and {{b}}"));

class Fetcher {
  async fetchVal(): Promise<number> {
    return 41;
  }
}
console.log("async", await chainedAsync(new Fetcher()));
