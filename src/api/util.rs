//! `node:util`.
//!
//! `format` and `inspect` are the two the rest of node is written in terms of:
//! `console.log` is `format`, and `format`'s `%o` is `inspect`. Both are here
//! rather than reimplemented, so the three cannot disagree about how a value
//! is written.
//!
//! `types` is the interesting half. Every one of those predicates asks what a
//! value is, and here that is a question the checker has already answered, so
//! each folds to `true` or `false` during compilation. node has to look.

use super::*;

members! {
    "util" {
        // The walk `console.log` uses, with the sink swapped for a buffer.
        rest format() -> Str = Lower::Custom(crate::build::lower::console::util_text);
        // Declared and not built: the options are what makes it different from
        // `format`, and `colors` and `depth` both change the output. Accepting
        // the object and ignoring it would answer something node does not.
        rest formatWithOptions() -> Str = Lower::Todo;
        // One value, written as it would appear inside a container: a string
        // comes back quoted, which is the difference from `format("%s", x)`.
        rest inspect() -> Str = Lower::Custom(crate::build::lower::console::util_text);

        // Pure string work, and none of it needs a type the checker has to
        // narrow first.
        fn stripVTControlCharacters(Str) -> Str =
            Lower::Rt("ts_strip_vt", &[At(0)]);
        // `styleText(format, text[, options])`. The format is one style name
        // or a list of them applied in order, and the codes are written only
        // where the destination is a terminal unless `validateStream: false`
        // says otherwise; both are node's own rules.
        //
        // The first parameter is `unknown` because this table has no spelling
        // for `string | string[]`: a union with no layout in common is
        // interned per program and this list is `'static`. The lowering is
        // what refuses anything else, by name and before the program runs,
        // where node throws at the call.
        opt2 styleText(Unknown, Str, Opts) -> Str =
            Lower::Custom(crate::build::lower::console::style_text);
        // A string here cannot hold a lone surrogate at all, which
        // `examples/divergent/surrogates.ts` records, so this is the identity
        // and says so rather than pretending to repair something.
        fn toUSVString(Str) -> Str = Lower::Rt("ts_str_to_well_formed", &[At(0)]);

        // Declared and not built, each for a reason that is not effort.
        //
        // These three take a function and hand back another one, which is a
        // value this compiler does not make at run time: every function here
        // is a symbol the linker resolved.
        fn promisify(Str) -> Str = Lower::Todo;
        fn callbackify(Str) -> Str = Lower::Todo;
        fn deprecate(Str, Str) -> Str = Lower::Todo;
        // Prototype surgery on a class, and a class is not a value here.
        fn inherits(Str, Str) -> Void = Lower::Todo;
        // A structural comparison of two values of any type, which needs the
        // dynamic tier to compare two things the checker did not relate.
        fn isDeepStrictEqual(Str, Str) -> Bool = Lower::Todo;
        // `NODE_DEBUG` selects these at run time and the result is a function.
        fn debuglog(Str) -> Str = Lower::Todo;
        fn parseArgs(Str) -> Str = Lower::Todo;
        fn parseEnv(Str) -> Str = Lower::Todo;
        fn getCallSites() -> Str = Lower::Todo;
        fn getSystemErrorName(Num) -> Str = Lower::Todo;
        fn getSystemErrorMessage(Num) -> Str = Lower::Todo;
        fn getSystemErrorMap() -> Str = Lower::Todo;
        fn aborted(Str, Str) -> Str = Lower::Todo;
        fn transferableAbortController() -> Str = Lower::Todo;
        fn transferableAbortSignal(Str) -> Str = Lower::Todo;
    }

    // Each of these asks what a value is, and the checker has already
    // answered: every one folds to `true` or `false` during compilation, so a
    // program that guards on one has no test left in it at all. node has to
    // look at the value.
    "util.types" {
        fn isAnyArrayBuffer(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isArrayBuffer(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isArgumentsObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isArrayBufferView(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isAsyncFunction(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBigInt64Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBigUint64Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBooleanObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBoxedPrimitive(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isCryptoKey(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isDataView(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isDate(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isExternal(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isFloat16Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isFloat32Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isFloat64Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isGeneratorFunction(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isGeneratorObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isInt8Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isInt16Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isInt32Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isKeyObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isMap(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isMapIterator(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isModuleNamespaceObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isNativeError(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isNumberObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isPromise(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isProxy(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isRegExp(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSet(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSetIterator(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSharedArrayBuffer(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isStringObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSymbolObject(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isTypedArray(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint8Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint8ClampedArray(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint16Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint32Array(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isWeakMap(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isWeakSet(Str) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
    }
}
