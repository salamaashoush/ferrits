// A component, hosted: `hi.wasm` is a core module wrapped for a WASI 0.2
// host, importing `wasi:cli/stdout` and `wasi:io/streams` and exporting
// `wasi:cli/run`, which is what `start` calls on it. The reader links the
// component's instances where the program is compiled, lowers the two host
// calls onto this runtime's own streams and compiles the linking modules
// beside the program's own; nothing of the component survives to run time.
//
// The bytes are `hi.wat`, a twelve-line core module, wrapped by wasm-tools:
// `wasm-tools component embed --world wasi:cli/command@0.2.12 <wit> hi.wat`
// and then `wasm-tools component new`, which is what `wasm-component-ld`
// does to this compiler's own `--target wasm32-wasip2` output.
//
// bun-diverges: bun has no `node:wasi` at all, and node's cannot instantiate
// a component either, so `main.reference.ts` beside this is the same
// program written out by hand.
import { WASI } from "node:wasi";
import * as prog from "./hi.wasm";

const wasi = new WASI({ version: "preview1", args: ["hi"], env: {}, preopens: {}, returnOnExit: false });
wasi.start(prog);
console.log("after the component");
