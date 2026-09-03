//! `JSON`.
//!
//! `stringify` is the half the type information pays for. The checker knows
//! the layout of what it was handed, so the call lowers to a flat sequence of
//! appends: the field names are constants, the order is the layout's, and
//! nothing at run time asks a value what it is. There is no document built
//! first and no dispatch per value, which is the difference between this and
//! every other implementation of it.
//!
//! What that costs is that the argument's type has to be one the checker can
//! walk. A `Map`, a `Set`, a promise or a function each answer something the
//! standard defines and nobody means, so each is refused by name rather than
//! quietly written as `{}`.
//!
//! Neither the signature nor the lowering is a line here: what `stringify`
//! takes is any type at all and what it does with one depends on which, so
//! both halves are in `infer.rs` and `build.rs` the way `Array.from`'s are.
//!
//! `parse` is the other half and cannot be any of that: nothing knows a
//! document's shape until it has been read. What it answers is `unknown`,
//! which `ty.rs` describes as the closed set of shapes a value from outside
//! the program can have, and a program narrows one by `typeof`,
//! `Array.isArray` or a comparison with `null`. The reader is
//! `runtime/json.c`, beside the writer, and it builds the same tagged pointer
//! the emitter builds for a sum, so nothing translates between the two
//! afterwards.

use super::*;

members! {
    "JSON" {
        opt1 stringify(Str, Str, Num) -> Str = Lower::Custom(crate::build::lower::json::stringify);
        // The reviver is the second argument, declared so the surface says
        // what node's is and refused by name rather than ignored: it is a call
        // per name and per value with `this` bound to the holder, and a
        // document parsed as if it were not there is a divergence.
        opt1 parse(Str, (Fn(Str, Unknown) -> Unknown)) -> Unknown =
            Lower::Custom(crate::build::lower::json::parse);
        // ES2026's JSON.parse source text access. `rawJSON` answers text
        // `stringify` writes out verbatim, which is how a program round-trips
        // a number too large for a double without losing digits.
        //
        // The brand is `Ty::RawJson` and nothing at run time: the
        // specification puts a hidden slot on an object so that `stringify`
        // can tell one from an ordinary object with a `rawJSON` property, and
        // here the type says it. What a program can see is the same either
        // way, which is what `examples/conformance/json_raw.ts` holds.
        //
        // The reviver's third argument, which carries `source`, is the other
        // half of the same proposal and waits on the reviver itself, refused
        // by name above.
        fn rawJSON(Str) -> RawJson = Lower::Rt("ts_json_raw_new", &[At(0)]);
        // Any type at all, so the answer comes from which one rather than from
        // a signature: `Array.isArray` is here for the same reason.
        fn isRawJSON(_) -> Bool = Lower::Custom(crate::build::lower::json::is_raw);
    }
}
