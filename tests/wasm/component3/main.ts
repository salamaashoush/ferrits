// A WASI 0.3 component, hosted: `hi.wasm` is a core module wrapped for a
// preview 3 host, importing `wasi:cli/stdout`'s `write-via-stream` and the
// stream and future built-ins beside it, and exporting `wasi:cli/run`,
// which is what `start` calls on it. The reader links the component where
// the program is compiled, the built-ins become thunks over the runtime's
// own streams, and the line is written as the module writes it.
//
// The bytes are `hi.wat`, wrapped by wasm-tools:
// `wasm-tools component embed --world wasi:cli/command@0.3.0 <wit> hi.wat`
// and then `wasm-tools component new`, which is what `wasm-component-ld`
// does to this compiler's own `--target wasm32-wasip3` output.
//
// bun-diverges: bun has no `node:wasi` at all, and node's cannot instantiate
// a component either, so `main.reference.ts` beside this is the same
// program written out by hand.
import { WASI } from "node:wasi";
import * as prog from "./hi.wasm";

const wasi = new WASI({ version: "preview1", args: ["hi"], env: {}, preopens: {}, returnOnExit: false });
wasi.start(prog);
console.log("after the component");
