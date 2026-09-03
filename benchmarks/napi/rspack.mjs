import { createRequire } from "node:module";
const { minify, minifySync } = createRequire(import.meta.url)("@rspack/binding");
const out = minifySync("const x = 1 + 2; console.log(x);", "{}");
console.log(out.code);
console.log(out.diagnostics.length);

const done = await minify("const y = 2 * 3; console.log(y);", "{}");
console.log(done.code);
console.log(done.diagnostics.length, done.map);
