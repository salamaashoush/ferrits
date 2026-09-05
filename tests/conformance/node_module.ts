// bun-diverges: bun's `builtinModules` has no `node:test` in it, while its own
// `isBuiltin("node:test")` is true. Node lists it, and node is the reference.
// `node:module`, the half of it that is a question about the module graph.
//
// Both members are answered while compiling: the list is `api::MODULES`, which
// is what an `import` is resolved against, so a module added there appears in
// both without anything else being told, and `isBuiltin` of a name written out
// is a constant with no array left at run time.
import { builtinModules, isBuiltin } from "node:module";

console.log(isBuiltin("fs"), isBuiltin("node:path"), isBuiltin("express"));
console.log(isBuiltin("os"), isBuiltin("node:readline/promises"));
console.log(builtinModules.includes("os"), builtinModules.includes("nope"));
console.log(builtinModules.every((m) => isBuiltin(m)));

// Not written out, so the answer is a scan of the same list rather than a
// constant. What the two forms answer has to be the same.
const asked: string[] = ["util", "http", "nothing-like-this"];
for (const name of asked) console.log(name, isBuiltin(name));

// A module whose only spelling is the prefixed one. Node resolves the bare
// name out of `node_modules` and answers `MODULE_NOT_FOUND`, so `isBuiltin`
// is false for it and the array carries the prefixed spelling instead. The
// array used to spell every name bare, which contradicted the predicate
// beside it.
console.log(isBuiltin("test"), isBuiltin("node:test"));
console.log(builtinModules.includes("test"), builtinModules.includes("node:test"));
