// The same program written node's way: the module is read at run time,
// compiled by the engine and instantiated against the import object the `WASI`
// object builds. `main.ts` beside this reaches the same module through an
// `import`, and `just conformance` requires the two to print the same thing.
//
// This file is the engines' half and is never compiled here: bytes reached at
// run time have no type section when the program is built, so
// `new WebAssembly.Module` over them is refused by name.
import { WASI } from "node:wasi";
import { readFileSync } from "node:fs";

// The `lib` this project checks against has no `WebAssembly`, so the two names
// this file needs are declared here rather than the whole surface being pulled
// in for one file. Both engines have them.
declare const WebAssembly: {
  Module: new (bytes: Uint8Array) => object;
  Instance: new (module: object, imports: object) => object;
};

const wasi = new WASI({
  version: "preview1",
  args: ["wasi", "one", "two"],
  env: { EXAMPLE: "yes" },
  preopens: { "/sandbox": "tests/wasm/wasi" },
  returnOnExit: false,
});
const bytes = readFileSync(new URL("./wasi.wasm", import.meta.url));
const mod = new WebAssembly.Module(bytes);
const instance = new WebAssembly.Instance(mod, wasi.getImportObject());
wasi.start(instance);
