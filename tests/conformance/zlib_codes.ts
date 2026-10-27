// tsc-diverges: TS2305 -- `@types/node` does not declare `zlib.codes`, which
// node exports and documents.
//
// `zlib.codes` reads both ways: each name to its code and each code, as a
// string key, back to its name. The integer keys print first, which is the
// engine's order for an object and not the order they were added in.
import { codes, constants } from "node:zlib";
console.log(codes);
console.log(Object.keys(codes).join(","));
console.log(codes.Z_DATA_ERROR, codes["-3"], codes[String(constants.Z_BUF_ERROR) as "-5"]);
