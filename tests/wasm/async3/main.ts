// The async half of the canonical ABI, hosted: `x.wasm` is a component that
// starts a subtask on the monotonic clock and waits for it through a
// waitable set, rendezvous a stream and a future between two ends it holds
// itself, cancels a read nothing will answer, and carries a message through
// an error context. Each check that holds writes its letter, and a check
// that does not writes an `x`; the line reaches stdout through a stream
// the host consumes.
//
// The bytes are `x.wat`, wrapped by wasm-tools the way `component3/` is.
// wasmtime 48 runs the same component to the same line with
// `-W component-model-async=y -W component-model-error-context=y`.
//
// bun-diverges: bun has no `node:wasi` at all, and node's cannot instantiate
// a component either, so `main.reference.ts` beside this is the same
// program written out by hand.
import { WASI } from "node:wasi";
import * as prog from "./x.wasm";

const wasi = new WASI({ version: "preview1", args: ["x"], env: {}, preopens: {}, returnOnExit: false });
wasi.start(prog);
console.log("after the component");
