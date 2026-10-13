//! `node:module`.
//!
//! Two of these are questions about the module graph, which is settled before
//! the program runs, so both are answered here rather than by the runtime.
//! The rest load code by name at run time, which is what a compiler that
//! resolves every import ahead of time does not do, and each says so.

use super::*;

const RESOLVES: &str = "this loads or resolves code by a name computed at run \
                        time, and every import here is resolved while compiling";
const SOURCE_MAPS: &str = "a compiled program has no JavaScript frames for a \
                           source map to name";

members! {
    "module" {
        // The names this compiler implements, which is `MODULES` itself: the
        // array is built at the call from the same list `import` is resolved
        // against, so the two cannot disagree about what a builtin is.
        prop builtinModules() -> [Str] =
            Lower::CustomProp(crate::build::lower::module::builtin_modules);
        fn isBuiltin(Str) -> Bool =
            Lower::Custom(crate::build::lower::module::is_builtin);

        // Declared and not going to be built, all for one reason: each of the
        // first four loads or resolves code by a name computed at run time,
        // and every import here is resolved while compiling. A program that
        // needs one is told which.
        fn createRequire(Str) -> Str = Lower::Refused(RESOLVES);
        fn register(Str) -> Str = Lower::Refused(RESOLVES);
        fn syncBuiltinESMExports() -> Str = Lower::Refused(RESOLVES);
        // The same, once removed: it answers where a specifier's package
        // manifest is, which means resolving the specifier.
        fn findPackageJSON(Str, Str) -> Str = Lower::Refused(RESOLVES);

        // A cache of compiled JavaScript, which a compiled program has no use
        // for: what it would cache is already in the binary. A program asks
        // for one all the same, before it does anything else, so the answer
        // is the one node gives where the cache is switched off: the status
        // that says so, no directory, and nothing written.
        opt0 enableCompileCache(Str) -> _ from compile_cache_ty =
            Lower::Rt("ts_module_enable_compile_cache", &[Ops]);
        fn flushCompileCache() -> Void = Lower::Rt("ts_module_flush_compile_cache", &[]);
        fn getCompileCacheDir() -> (Opt<Str>) = Lower::Rt("ts_module_compile_cache_dir", &[]);

        // Types are erased by the type checker here rather than by a
        // transform, and there is no JavaScript text on the other side of it
        // to hand back.
        fn stripTypeScriptTypes(Str) -> Str =
            Lower::Refused("types are erased by the checker here rather than by a \
                            transform, so there is no JavaScript text to answer with");

        // Every frame the program had was compiled away, so there is nothing
        // for a source map to name. `process.setSourceMapsEnabled` says the
        // same thing about the same absence.
        fn getSourceMapsSupport() -> Str = Lower::Refused(SOURCE_MAPS);
        fn setSourceMapsSupport(Bool) -> Str = Lower::Refused(SOURCE_MAPS);
    }

    // What `enableCompileCache` answers with, by name.
    "module.constants.compileCacheStatus" {
        prop FAILED() -> Num = Lower::Const(I(0));
        prop ENABLED() -> Num = Lower::Const(I(1));
        prop ALREADY_ENABLED() -> Num = Lower::Const(I(2));
        prop DISABLED() -> Num = Lower::Const(I(3));
    }
}

fn compile_cache_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "CompileCache")
}
