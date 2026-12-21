//! `Error` and its statics.
//!
//! The class itself is declared by the program and laid out by the compiler,
//! which is why only the statics are here.

use super::*;

/// Why V8's three stack-shaping statics are not built.
const V8_STACK: &str = "it is V8's own rather than any edition of ECMAScript, and it shapes a \
                        stack of JavaScript frames; there are none here, every one having been \
                        compiled away";

members! {
    // `name: message`, which `console.log` and an uncaught error already write
    // and which nothing yet lets a program ask for.
    "Error.prototype" {
        fn toString() -> Str = Lower::Rt("ts_error_to_str", &[Arg::Recv]);
    }

    "Error" {
        // Every type there is, which is why the parameter is `_`: a program
        // asks this of a value it has not narrowed, and `Str` would have made
        // the question unaskable of anything else.
        fn isError(_) -> Bool = Lower::Custom(crate::build::lower::error::is_error);
        // Captures the frameless stack header onto `targetObject` (matching
        // ferrits's `Error.prototype.stack` contract). Optional `constructorOpt`
        // is evaluated and accepted as in Node/V8.
        opt1 captureStackTrace(_, _) -> Void = Lower::Custom(crate::build::lower::error::capture_stack_trace);

        // V8's own, which node therefore has and which no edition of
        // ECMAScript does. They are here because the surface is measured
        // against what a program can reach in node, and refused because
        // shaping a stack is a decision about V8 rather than about the
        // language: there are no JavaScript frames here to walk, every one
        // having been compiled away.
        prop stackTraceLimit() -> Num = Lower::Refused(V8_STACK);
        fn prepareStackTrace(_, _) -> _ = Lower::Refused(V8_STACK);
        fn appendStackTrace(_, _) -> Void = Lower::Refused(V8_STACK);
    }
}
