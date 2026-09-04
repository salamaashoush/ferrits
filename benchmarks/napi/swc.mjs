import { createRequire } from "node:module";
const { transform, transformSync, getTargetTriple } = createRequire(import.meta.url)(
  "@swc/core/binding.js",
);

console.log(getTargetTriple());

const options = Buffer.from(
  JSON.stringify({
    filename: "input.ts",
    jsc: { parser: { syntax: "typescript" }, target: "es2022" },
  }),
);
console.log(transformSync("const x: number = 1 + 2;", false, options).code.trim());

const signal = new AbortController().signal;
console.log((await transform("const y: string = 'b';", false, options, signal)).code.trim());
console.log((await transform("const z: boolean = true;", false, options)).code.trim());
