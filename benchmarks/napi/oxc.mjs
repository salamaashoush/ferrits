import { createRequire } from "node:module";
const { rawTransferSupported } = createRequire(import.meta.url)(
  "oxc-parser/src-js/bindings.js",
);
console.log(rawTransferSupported());
