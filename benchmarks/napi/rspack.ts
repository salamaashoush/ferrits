import { minify, minifySync } from "@rspack/binding";
const out = minifySync("const x = 1 + 2; console.log(x);", "{}");
console.log(out.code);
console.log(out.diagnostics.length);

// The same through the asynchronous half, which is where rspack answers from a
// thread of its own: napi-rs runs the future on its own runtime and the settle
// arrives here through a threadsafe function.
const done = await minify("const y = 2 * 3; console.log(y);", "{}");
console.log(done.code);
console.log(done.diagnostics.length, done.map);
