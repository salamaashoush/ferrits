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
        // where the stream the options name takes colour unless
        // `validateStream: false` says otherwise; both are node's own rules.
        //
        // The first parameter is `unknown` because this table has no spelling
        // for `string | string[]`: a union with no layout in common is
        // interned per program and this list is `'static`. What is not a name
        // is refused where node refuses it, at the call and in node's words.
        //
        // The options are a layout and not an `Opts` read off a literal,
        // because a program keeps this member as a value and calls it later:
        // the function it holds needs a type for the bag it is handed, and
        // `{ stream }` written at that call is built as one.
        opt2 styleText(Unknown, Str, (Opt<(Rec<StyleTextOptions>)>)) -> Str
            value crate::build::lower::console::style_text_value =
            Lower::Custom(crate::build::lower::console::style_text);
        // A string here cannot hold a lone surrogate at all, which
        // `tests/divergent/surrogates.ts` records, so this is the identity
        // and says so rather than pretending to repair something.
        fn toUSVString(Str) -> Str = Lower::Rt("ts_str_to_well_formed", &[At(0)]);

        // Declared and not built, each for a reason that is not effort.
        //
        // These three take a function and hand back another one, and this line
        // used to say the second half was what stopped them: a function this
        // compiler makes at run time. That is wrong, and one program disproves
        // it -- `function make(n) { return (x) => x + n }` answers a closure
        // and calling it works. What stops them is the *argument*. Nobody
        // writes `promisify` over a function a program declared; every use
        // there is names a builtin, `promisify(fs.readFile)` and
        // `promisify(zlib.gzip)`, and a table member is not a value here:
        // `const f = fs.readFile` is refused by the MIR builder. Building
        // these before that would serve the calls nobody makes.
        fn promisify(Str) -> Str = Lower::Todo;
        fn callbackify(Str) -> Str = Lower::Todo;
        fn deprecate(Str, Str) -> Str = Lower::Todo;
        // Prototype surgery on a class, and a class is not a value here.
        fn inherits(Str, Str) -> Void = Lower::Todo;
        // Node 26.10's three. `debounce` and `throttle` answer a function made
        // at run time around the one they are given, and `markPromiseAsHandled`
        // reaches into a promise's rejection tracking.
        opt1 debounce(_, Num, Opts) -> _ = Lower::Todo;
        opt1 throttle(_, Num, Opts) -> _ = Lower::Todo;
        fn markPromiseAsHandled(_) -> Void = Lower::Todo;
        // The same walk `assert.deepStrictEqual` is, answering rather than
        // throwing. One implementation on purpose: the list of what counts as
        // equal lived in three places once, in `crypto`, and the disagreement
        // between them was a segmentation fault several statements after the
        // call that was wrong.
        fn isDeepStrictEqual(_, _) -> Bool =
            Lower::Custom(crate::build::lower::assert::is_deep_strict_equal);
        // `NODE_DEBUG` selects these at run time and the result is a function.
        fn debuglog(Str) -> Str = Lower::Todo;
        // `parseArgs`'s result is `{ values, positionals }` where `values`
        // is a layout read off the `options` object written at the call: each
        // key's `type` and `multiple` decide whether its field is a string, a
        // boolean or an array of one. That is a shape a rule would have to
        // intern from a nested object literal, and `api::Ret` has no way to
        // walk one; keeping that list short is what stops it growing into a
        // second type checker.
        fn parseArgs(Str) -> Str = Lower::Todo;
        // Node's own `.env` reader, whose rules are written out beside the
        // parser in `runtime/text.c`. `Record<string, string>` is exactly what
        // it answers, so this one needs no rule at all.
        fn parseEnv(Str) -> (Record<Str>) = Lower::Rt("ts_parse_env", &[At(0)]);
        fn getCallSites() -> Str = Lower::Todo;
        // The same libuv table `fs` throws from, answered rather than raised.
        // Node numbers an entry by the negative of its `errno`, so `-2` is
        // `ENOENT`, and the fourteen the resolver invents carry libuv's own
        // number instead. A value that is not a negative integer is a
        // `RangeError` in node's words and an unknown one answers
        // `Unknown system error -999` rather than refusing, which is what node
        // answers for both members.
        fn getSystemErrorName(Num) -> Str =
            Lower::Rt("ts_uv_error_text", &[At(0), Const(B(false))]);
        fn getSystemErrorMessage(Num) -> Str =
            Lower::Rt("ts_uv_error_text", &[At(0), Const(B(true))]);
        // The whole list, keyed the way node keys it. The value is a
        // two-element array rather than a tuple because a tuple is a layout
        // the compiler owns and the runtime has never seen one; node's is an
        // array too, so `Array.isArray` agrees.
        fn getSystemErrorMap() -> (Map<Num, [Str]>) =
            Lower::Rt("ts_uv_error_map", &[]);
        fn aborted(Str, Str) -> Str = Lower::Todo;
        fn transferableAbortController() -> Str = Lower::Todo;
        fn transferableAbortSignal(Str) -> Str = Lower::Todo;
    }

    // Each of these asks what a value is, and the checker has already
    // answered: every one folds to `true` or `false` during compilation, so a
    // program that guards on one has no test left in it at all. node has to
    // look at the value.
    //
    // The parameter is `_` because it is every type there is: what these take
    // is whatever the program has, and `Str` was a placeholder that read as a
    // constraint. It was never checked until the three call paths became one,
    // and then `util.types.isDate(d)` stopped compiling.
    "util.types" {
        fn isAnyArrayBuffer(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isArrayBuffer(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isArgumentsObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isArrayBufferView(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isAsyncFunction(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBigInt64Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBigUint64Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBooleanObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isBoxedPrimitive(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isCryptoKey(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isDataView(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isDate(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isExternal(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isFloat16Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isFloat32Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isFloat64Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isGeneratorFunction(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isGeneratorObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isInt8Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isInt16Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isInt32Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isKeyObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isMap(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isMapIterator(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isModuleNamespaceObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isNativeError(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isNumberObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isPromise(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isProxy(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isRegExp(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSet(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSetIterator(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSharedArrayBuffer(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isStringObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isSymbolObject(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isTypedArray(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint8Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint8ClampedArray(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint16Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isUint32Array(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isWeakMap(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
        fn isWeakSet(_) -> Bool = Lower::Custom(crate::build::lower::util::type_is);
    }
}
