// swc compiling TypeScript, out of the addon `@swc/core` installs for this
// platform. The loader is what the specifier names and the resolver picks the
// platform package; `binding.d.ts` beside it is napi-rs's own and is what the
// call sites are compiled against.
import { transform, transformSync, getTargetTriple } from "@swc/core/binding.js";

console.log(getTargetTriple());

const options = Buffer.from(
  JSON.stringify({
    filename: "input.ts",
    jsc: { parser: { syntax: "typescript" }, target: "es2022" },
  }),
);
console.log(transformSync("const x: number = 1 + 2;", false, options).code.trim());

// The asynchronous half, and the `AbortSignal` every one of swc's eight
// asynchronous exports takes: what the addon is handed is an object carrying
// this program's own signal, with `onabort` for it to write.
const signal = new AbortController().signal;
console.log((await transform("const y: string = 'b';", false, options, signal)).code.trim());
console.log((await transform("const z: boolean = true;", false, options)).code.trim());
