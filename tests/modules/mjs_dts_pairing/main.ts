// Dual ESM+CJS packages ship `.mjs` beside `.d.ts` (not `.d.mts`), emit
// esbuild `const _Foo = class _Foo {}; let Foo = _Foo;`, erase generic base
// class arguments, and use overloaded `.d.ts` signatures over `(...args)` or
// multi-parameter JS implementations.
import { Widget, StringPipe, joinArgs } from "dual-pkg";

const w1 = new Widget("card");
const w2 = new Widget("btn", "ok");
console.log(w1.describe("d"));
console.log(w2.describe("d"));
console.log(w1.render({ target: "gpu" }));
console.log(w2.render("canvas", 4));
Widget.scale = 3;
console.log(Widget.scale, w1.render("hud"));

const sp = new StringPipe("webgpu");
console.log(sp.read());
console.log(joinArgs("a"), joinArgs("a", "b"));
