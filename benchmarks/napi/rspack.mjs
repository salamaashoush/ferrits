import { createRequire } from "node:module";
const { minifySync } = createRequire(import.meta.url)("@rspack/binding");
const out = minifySync("const x = 1 + 2; console.log(x);", "{}");
console.log(out.code);
console.log(out.diagnostics.length);
