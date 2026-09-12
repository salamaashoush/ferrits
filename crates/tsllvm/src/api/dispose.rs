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
//! `using` is built. `[Symbol.dispose]` and `[Symbol.asyncDispose]` are read
//! as method names beside the two iteration symbols, and each `using` opens a
//! scope over what follows it, so the reverse order and the `SuppressedError`
//! that a disposal throwing over an exception makes both fall out of the
//! nesting rather than being arranged. `tests/conformance/using_disposal.ts`
//! holds the whole of it against node.
//!
//! Three things are still refused by name. `await using` suspends where its
//! scope exits, so every path out of one becomes a state the coroutine has to
//! carry. `using` at the top level of a module is not a statement list this
//! builder walks as one, and a block is. And `for (using x of xs)` binds
//! outside the turn the disposal belongs to.
//!
//! `SuppressedError` is synthesized with the native Error subclasses. Its
//! fields and constructor use the ordinary class and MIR ownership paths.
//!
//! The two stacks are declared so that `new DisposableStack()` names what it
//! is waiting on rather than reading as a class nobody wrote.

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

}
