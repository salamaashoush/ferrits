// The three node specifiers that are a second spelling of a surface reachable
// from the module beside them: `node:assert/strict` is `assert.strict`,
// `node:util/types` is `util.types` and `node:path/posix` is `path.posix`.
// One list of members serves both spellings, so what this pins is that the
// members answer the same thing whichever way a program reached them.
import strict from "node:assert/strict";
import { deepStrictEqual } from "node:assert/strict";
import assert from "node:assert";
import * as types from "node:util/types";
import util from "node:util";
import posix from "path/posix";
import path from "node:path";
import { builtinModules, isBuiltin } from "node:module";

strict.equal(1, 1);
deepStrictEqual({ a: [1] }, { a: [1] });
assert.equal(1, 1);
let threw = "no";
try {
  strict.equal(1, 2);
} catch {
  threw = "yes";
}
console.log(threw);

console.log(types.isDate(new Date()), types.isRegExp(/a/), types.isPromise(Promise.resolve(1)));
console.log(util.types.isDate(new Date()));

console.log(posix.join("a", "..", "b", "c.txt"), posix.sep, posix.delimiter);
console.log(path.posix.extname("x/y.tar.gz"), posix.extname("x/y.tar.gz"));

// The specifier is in `module.builtinModules` because node's is, which is the
// reason it belongs in the list at all rather than only in the alias table.
for (const m of ["assert/strict", "util/types", "path/posix"]) {
  console.log(m, builtinModules.includes(m), isBuiltin(m), isBuiltin(`node:${m}`));
}
