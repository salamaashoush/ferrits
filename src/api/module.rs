//! `node:module`.
//!
//! Two of these are questions about the module graph, which is settled before
//! the program runs, so both are answered here rather than by the runtime.
//! The rest load code by name at run time, which is what a compiler that
//! resolves every import ahead of time does not do, and each says so.

use super::*;

members! {
    "module" {
        // The names this compiler implements, which is `MODULES` itself: the
        // array is built at the call from the same list `import` is resolved
        // against, so the two cannot disagree about what a builtin is.
        prop builtinModules() -> [Str] =
            Lower::CustomProp(crate::build::lower::module::builtin_modules);
        fn isBuiltin(Str) -> Bool =
            Lower::Custom(crate::build::lower::module::is_builtin);

        // Declared and not built, all for one reason: each loads or resolves
        // code by a name computed at run time, and every import here is
        // resolved while compiling. A program that needs one is told which.
        fn createRequire(Str) -> Void = Lower::Todo;
        fn register(Str) -> Void = Lower::Todo;
        fn syncBuiltinESMExports() -> Void = Lower::Todo;
        fn findPackageJSON(Str) -> Str = Lower::Todo;
        fn enableCompileCache(Str) -> Void = Lower::Todo;
        fn flushCompileCache() -> Void = Lower::Todo;
        fn getCompileCacheDir() -> Str = Lower::Todo;
        fn stripTypeScriptTypes(Str) -> Str = Lower::Todo;
        fn getSourceMapsSupport() -> Void = Lower::Todo;
        fn setSourceMapsSupport(Bool) -> Void = Lower::Todo;
        fn constants() -> Void = Lower::Todo;
    }
}
