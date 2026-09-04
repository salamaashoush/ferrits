// oxc parsing, out of the addon `oxc-parser` installs for this platform.
//
// `parseSync` answers a `ParseResult`, which is a class napi-rs declared: an
// object on the other side of the boundary whose members are its own getters,
// so `r.errors` is the addon's accessor running rather than a load.
//
// `r.program` is not read, and that is oxc's shape rather than a gap here: its
// generated declarations say `Program` while the binding answers the JSON its
// JavaScript wrapper parses, so the two disagree about that one member.
import { parse, parseSync, rawTransferSupported } from "oxc-parser/src-js/bindings.js";

console.log(rawTransferSupported());

const ok = parseSync("ok.js", "let x = 1");
console.log(ok.errors.length, ok.comments.length);

const bad = parseSync("bad.js", "let = ;");
console.log(bad.errors.length > 0);

// The same through the asynchronous half, which answers `Promise<ParseResult>`:
// a class the addon declared, one turn of the loop later.
const later = await parse("later.js", "let y = 2");
console.log(later.errors.length, later.comments.length);
