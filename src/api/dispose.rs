//! Explicit Resource Management, which is ES2027 and is syntax before it is a
//! surface.
//!
//! `using r = x` disposes `r` at scope exit, in reverse declaration order, on
//! the normal path and on the throwing path alike. That sits directly on top
//! of the reference counting: this compiler already releases through landing
//! pads, and a disposal is another thing that has to happen there in a fixed
//! order relative to those releases. `just rc` and `just sanitize` are the
//! gates for it rather than `cargo build`.
//!
//! Two things are in the way before any of that, and neither is here.
//! `[Symbol.dispose]() {}` is a computed method name, which this compiler
//! accepts only for `[Symbol.iterator]` and `[Symbol.asyncIterator]`; and
//! `Symbol` is not a type, which `src/api/symbol.rs` says and `ROADMAP.md`
//! lists. So the well-known symbol half has to be decided before the syntax
//! half is worth writing.
//!
//! The three classes are declared so that `new DisposableStack()` names what
//! it is waiting on rather than reading as a class nobody wrote.

use super::*;

members! {
    "DisposableStack" {
        prop disposed() -> Bool = Lower::Todo;
        fn use(_) -> _ = Lower::Todo;
        fn adopt(_, _) -> _ = Lower::Todo;
        fn defer(_) -> Void = Lower::Todo;
        fn move() -> _ = Lower::Todo;
        fn dispose() -> Void = Lower::Todo;
    }

    "AsyncDisposableStack" {
        prop disposed() -> Bool = Lower::Todo;
        fn use(_) -> _ = Lower::Todo;
        fn adopt(_, _) -> _ = Lower::Todo;
        fn defer(_) -> Void = Lower::Todo;
        fn move() -> _ = Lower::Todo;
        fn disposeAsync() -> Void = Lower::Todo;
    }

    // What a `dispose` that throws while an exception is already in flight
    // produces. `error` and `suppressed` are own properties of the instance
    // rather than of the prototype, which is why an engine dump walks past
    // them and why they are written out here.
    "SuppressedError" {
        prop error() -> _ = Lower::Todo;
        prop suppressed() -> _ = Lower::Todo;
    }
}
