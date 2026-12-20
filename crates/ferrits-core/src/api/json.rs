//! `JSON`.
//!
//! `stringify` is the half the type information pays for. The checker knows
//! the layout of what it was handed, so the call lowers to a flat sequence of
//! appends: the field names are constants, the order is the layout's, and
//! nothing at run time asks a value what it is. There is no document built
//! first and no dispatch per value, which is the difference between this and
//! every other implementation of it.
//!
//! A type with no document of its own is what the standard says it is: a `Map`
//! and a `Set` are `{}`, a function and a symbol are left out of an object and
//! `null` in an array, and a `BigInt` is a `TypeError`. A type that can hold
//! itself is written by a function of its own, which keeps the path of what it
//! has open so that a value holding itself is node's `TypeError`. A replacer is
//! the one form decided a value at a time, and `build/lower/json_replace.rs`
//! is where.
//!
//! Neither the signature nor the lowering is a line here: what `stringify`
//! takes is any type at all and what it does with one depends on which, so
//! both halves are in `infer.rs` and `build.rs` the way `Array.from`'s are.
//!
//! `parse` is the same trade read backwards. Where the position it is written
//! in says what the document is, `JSON.parse(text) as Config`, the reader is
//! emitted from that type and builds the layout, and a document the compiler
//! can read is read while compiling; `build/lower/json_read.rs` is both. Where
//! nothing says, it answers `unknown`, which `ty.rs` describes as the closed
//! set of shapes a value from outside the program can have, and the reader is
//! `runtime/json.c`, beside the writer, building the same tagged pointer the
//! emitter builds for a sum.

use std::sync::Arc;
use super::*;

/// What `JSON` calls a reviver or a replacer as: the key and the value, on the
/// holder they came out of. The table's `Fn(..)` has no way to say a receiver,
/// so this is where the two callbacks get theirs.
pub fn holder_callback() -> Ty {
    let mut f = crate::ty::FnTy::new(vec![Ty::Str, Ty::Unknown], Ty::Unknown);
    f.this_param = Some(Arc::new(Ty::Unknown));
    Ty::Fn(Arc::new(f))
}

/// Reviver callback carrying ES2026's third `context: { source?: string }`
/// parameter, accepting 0, 1, 2, or 3 parameters.
pub fn holder_callback_with_ctx(ctx_shape: u32) -> Ty {
    let mut f = crate::ty::FnTy::new(vec![Ty::Str, Ty::Unknown, Ty::Shape(ctx_shape)], Ty::Unknown);
    f.this_param = Some(Arc::new(Ty::Unknown));
    Ty::Fn(Arc::new(f))
}

fn reviver_params(_: &[Ty], _: &[Ty], _: Option<&Ty>) -> Vec<Ty> {
    vec![Ty::Str, holder_callback()]
}

members! {
    "JSON" {
        opt1 stringify(Unknown, Unknown, Num) -> Str = Lower::Custom(crate::build::lower::json::stringify);
        // The reviver is called for every name and value from the leaves up,
        // by a walk emitted once a program, with the object or array holding
        // the value as its receiver: a `function` reviver reads that as
        // `this`, which is what the hint gives it a type for.
        opt1 parse(Str, (Fn(Str, Unknown) -> Unknown)) -> Unknown hint reviver_params =
            Lower::Custom(crate::build::lower::json::parse);
        // ES2026's JSON.parse source text access. `rawJSON` answers text
        // `stringify` writes out verbatim, which is how a program round-trips
        // a number too large for a double without losing digits.
        //
        // The brand is `Ty::RawJson` and nothing at run time: the
        // specification puts a hidden slot on an object so that `stringify`
        // can tell one from an ordinary object with a `rawJSON` property, and
        // here the type says it. What a program can see is the same either
        // way, which is what `tests/conformance/json_raw.ts` holds.
        //
        // The reviver's third argument, which carries `source`, is the other
        // half of the same proposal and is not built.
        fn rawJSON(Str) -> RawJson = Lower::Rt("ts_json_raw_new", &[At(0)]);
        // Any type at all, so the answer comes from which one rather than from
        // a signature: `Array.isArray` is here for the same reason.
        fn isRawJSON(_) -> Bool = Lower::Custom(crate::build::lower::json::is_raw);
    }
}
