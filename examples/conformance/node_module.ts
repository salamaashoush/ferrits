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
