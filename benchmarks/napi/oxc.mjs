import { createRequire } from "node:module";
const { parse, parseSync, rawTransferSupported } = createRequire(import.meta.url)(
  "oxc-parser/src-js/bindings.js",
);

console.log(rawTransferSupported());

const ok = parseSync("ok.js", "let x = 1");
console.log(ok.errors.length, ok.comments.length);

const bad = parseSync("bad.js", "let = ;");
console.log(bad.errors.length > 0);

const later = await parse("later.js", "let y = 2");
console.log(later.errors.length, later.comments.length);
