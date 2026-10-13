// `node:module`'s compile cache where nothing has switched it on: the names
// of the statuses, no directory, and a flush that has nothing to write.
import * as mod from "node:module";

console.log(
  mod.constants.compileCacheStatus.FAILED,
  mod.constants.compileCacheStatus.ENABLED,
  mod.constants.compileCacheStatus.ALREADY_ENABLED,
  mod.constants.compileCacheStatus.DISABLED,
);
console.log(mod.getCompileCacheDir(), mod.flushCompileCache());
process.getBuiltinModule("node:module")?.flushCompileCache?.();
console.log(typeof mod.enableCompileCache);
