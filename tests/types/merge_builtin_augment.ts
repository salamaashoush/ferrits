// ferrits-refuses: `node:wasi` is a built-in module, and `WASI.frobnicate` is not a member this compiler builds
//
// An augmentation of a built-in module adds nothing here: the module has
// no layout in the program to merge into. What it may do is redeclare a
// member this compiler builds and node's types have not got, which is how
// `WASI.handle` is told to tsc in `tests/wasm/http3/main.ts`; a member
// this compiler does not build is refused by name, since nothing would
// answer the call tsc then accepts.
import { WASI } from "node:wasi";

declare module "node:wasi" {
  interface WASI {
    frobnicate(): void;
  }
}

const wasi = new WASI({ version: "preview1", args: [], env: {}, preopens: {}, returnOnExit: false });
wasi.frobnicate();
