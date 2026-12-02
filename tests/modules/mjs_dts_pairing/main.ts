// Dual ESM+CJS packages ship `.mjs` beside `.d.ts` (not `.d.mts`), emit
// esbuild `const _Foo = class _Foo {}; let Foo = _Foo;`, erase generic base
// class arguments, use overloaded `.d.ts` signatures over `(...args)`, declare
// unannotated `private` fields, top-level static assignments, lookup shapes,
// dynamic dicts, unannotated private/rest methods, and `export declare const`.
import { Widget, StringPipe, joinArgs, nextUid, formatters, acceptWidget } from "dual-pkg";

const w1 = new Widget("card");
const w2 = new Widget("btn", "ok");
console.log(w1.describe("d"));
console.log(w2.describe("d"));
console.log(w1.render({ target: "gpu" }));
console.log(w2.render("canvas", 4));
Widget.scale = 3;
console.log(Widget.scale, w1.render("hud"));
console.log(w1.isWidget, w1.hit("low"), w1.hit("high"), w1.hit("other"));
console.log(acceptWidget(w1));
console.log(nextUid(), nextUid(), nextUid("tex"), nextUid("tex"));
console.log(formatters["px"]?.(16), formatters["pct"]?.(50));

const sp = new StringPipe("webgpu");
console.log(sp.read());
console.log(joinArgs("a"), joinArgs("a", "b"));
