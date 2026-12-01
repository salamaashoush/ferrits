//! `WeakMap` and `WeakSet`, which are a `Map` and a `Set` here, and `WeakRef`,
//! which is not built.
//!
//! Nothing a program can write observes whether a weak entry was collected. A
//! `WeakMap` has no `size`, is not iterable, and answers `has` for a key the
//! caller is holding by definition: a caller with no key cannot ask. So a
//! strong table answers every question a weak one does, with the same answer,
//! and the two differ only in what they retain. That is not nothing, and it is
//! written down here rather than left to be discovered: a program keeping a
//! table keyed by objects it goes on creating keeps them all, where under a
//! collector it would not.
//!
//! `WeakRef` is different in kind. Its `deref` answers `undefined` once the
//! object is gone, which is a question about collection and is the one thing a
//! strong reference cannot answer. It needs a count that tells a weak holder
//! from a strong one, which is a change to every header rather than a surface,
//! so it stays refused by name.
//!
//! The members are the `Map` and `Set` ones, reached through the same
//! lowering, because they are the same object.

use super::*;

members! {
    "WeakRef.prototype" {
        fn deref() -> Str = Lower::Todo;
    }

    // The same question `WeakRef` asks, from the other side: a callback that
    // runs when an object is collected observes collection, which nothing
    // here can answer while every reference is strong. Declared so the name
    // refuses itself rather than reading as a class nobody wrote.
    "FinalizationRegistry.prototype" {
        fn register(Str, Str) -> Void = Lower::Todo;
        fn unregister(Str) -> Bool = Lower::Todo;
    }
}
