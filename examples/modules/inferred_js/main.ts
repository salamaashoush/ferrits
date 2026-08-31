// A parameter with no annotation, and every call site that has one.
//
// `lib.js` is somebody else's compiled JavaScript: `lib.d.ts` describes the two
// functions it exports and says nothing about the four helpers underneath,
// because a declaration carries the public surface and nothing else. That is
// the ceiling the declaration pair runs into, and the way past it is that this
// is a whole-program compiler: every call `label` will ever get is in the file
// it was written in, so the calls are what say `field` is a `Field`.
//
// The chain is four deep. `render` is declared, so its parameters are known;
// `widest` takes its own from `render`'s call, `width` from `widest`'s, and
// `label` from both `width`'s and `render`'s, which agree. `prefix` is called
// once with a string literal and takes a `string`, not a `"info"`.
//
// `lib.d.ts` names `Field` through `./types.js`, whose types are in the
// `types.d.ts` standing next to it: a specifier resolves to the pair, so the
// type half is found on the half that has one.
import { render, tag } from "./lib.js";
import type { Field } from "./types.js";

const fields: Field[] = [
  { name: "name", long: "name", help: "who to greet" },
  { name: "loud", help: "shout" },
];

console.log(render(fields, 2));
console.log(tag());
