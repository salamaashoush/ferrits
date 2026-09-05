// `wasi_snapshot_preview1`, resolved where the module is compiled.
//
// Node builds an import object and hands it to `instantiate`, because node
// sees the module for the first time when the program runs. Here the imports
// are bound to runtime calls at build time, so what the `WASI` object is for
// is the state the module runs with: the arguments, the environment and the
// preopened directories, which are the sandbox. `main.reference.ts` beside
// this is the same program written node's way, and `just conformance` holds the two
// together.
//
// bun-diverges: bun has no `node:wasi` at all. node's half of this is
// `main.reference.ts`, because node cannot hand an import object through the
// ESM integration either; what it can do is read the bytes and instantiate
// them, which is the same module and the same host.
import { WASI } from "node:wasi";
import * as prog from "./wasi.wasm";

const wasi = new WASI({
  version: "preview1",
  args: ["wasi", "one", "two"],
  env: { EXAMPLE: "yes" },
  // Nothing outside this directory can be reached, and a path that tries to
  // climb out of it is refused rather than followed.
  preopens: { "/sandbox": "tests/wasm/wasi" },
  returnOnExit: false,
});
wasi.start(prog);
