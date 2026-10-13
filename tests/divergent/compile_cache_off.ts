// irreconcilable: a compiled program has no JavaScript to cache, so its compile cache is always off.
//
// Node compiles each module it loads and can keep what it compiled in a
// directory, which `module.enableCompileCache` switches on. What that would
// hold here is already the binary. A program asks for the cache before it does
// anything else, and refusing the call would refuse the program, so the call
// answers as node's does where `NODE_DISABLE_COMPILE_CACHE` is set: the
// status that says the cache is off, a message, and no directory. Nothing is
// written.
//
// Node without that variable answers `ENABLED` and the directory it made.
import * as mod from "node:module";

const answered = mod.enableCompileCache("./compile-cache-never-made");
console.log(answered.status === mod.constants.compileCacheStatus.DISABLED, typeof answered.message, answered.directory);
console.log(Object.keys(answered).join(","), mod.getCompileCacheDir());
