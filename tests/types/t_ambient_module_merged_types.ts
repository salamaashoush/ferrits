/// <reference path="./ambient_modules/merged_a.d.ts" />
// One `declare module "merged-parts"` written in two files, which is the shape
// `@types/node` has for every module it splits. The specifier names a view
// owning the exports and each declaration is a part keeping its own scope, so
// a name either part declares is found through the one specifier, a part may
// import from the view it is itself in, and the file that reaches the module
// second joins the view the first reached rather than starting another.
import type { Reading, Scaled, Pair } from "merged-parts";
const reading: Reading = { value: 7 };
const scaled: Scaled = { reading, factor: 3 };
const pair: Pair = { head: reading, tag: { text: "merged" } };
console.log(pair.head.value, pair.tag.text, scaled.factor * scaled.reading.value);
