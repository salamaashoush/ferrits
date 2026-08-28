//! `WeakMap`, `WeakSet` and `WeakRef`, none of which exists.
//!
//! A weak reference is what reference counting cannot express on its own: the
//! count has to distinguish a strong holder from a weak one, which is a change
//! to every header rather than a surface. `EventEmitter` is the first thing
//! here that will need it.

use super::*;

members! {
    "WeakMap.prototype" {
        fn get(Str) -> Str = Lower::Todo;
        fn set(Str, Str) -> Self = Lower::Todo;
        fn has(Str) -> Bool = Lower::Todo;
        fn delete(Str) -> Bool = Lower::Todo;
    }

    "WeakSet.prototype" {
        fn add(Str) -> Self = Lower::Todo;
        fn has(Str) -> Bool = Lower::Todo;
        fn delete(Str) -> Bool = Lower::Todo;
    }

    "WeakRef.prototype" {
        fn deref() -> Str = Lower::Todo;
    }
}
