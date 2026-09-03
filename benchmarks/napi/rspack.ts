import { minifySync } from "@rspack/binding";
const out = minifySync("const x = 1 + 2; console.log(x);", "{}");
console.log(out.code);
console.log(out.diagnostics.length);
