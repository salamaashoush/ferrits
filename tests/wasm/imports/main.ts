// A module whose imports a source file supplies, which is node's ESM
// integration: `x.wasm` imports `log`, `scale` and `memory` from `./env.ts`,
// and the reader binds each where the program is compiled. A function is
// called through the value thunk every named function has, so an `i32`
// crosses as a `number` and a result comes back the same way; the memory is
// the one `env.ts` made, handed to the module at the head of this file's top
// level, after `env.ts` has run and before anything here calls it.
//
// `x.wat` beside the bytes is the source, assembled with `wasm-tools parse`.
//
// bun-diverges: bun has no WebAssembly ESM integration at all.
import * as m from "./x.wasm";
import { memory } from "./env.ts";

console.log(m.run(7));
console.log(new Int32Array(memory.buffer)[2]);
