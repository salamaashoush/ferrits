//! `Map` and `Set`, which share a runtime object and most of a surface.
//!
//! Every lowering here is `Custom`. `set` and `add` take an interior pointer
//! out of the runtime and store through it with the counting either side, and
//! `entries` zips two snapshots into tuples the runtime knows nothing about.
//! What the table holds is the signature, which is where an arity that
//! disagrees with the lowering used to hide.

use super::*;

members! {
    "Map.prototype" {
        fn get(Key) -> (Opt<Val>) = Lower::Custom;
        fn set(Key, Val) -> Self = Lower::Custom;
        fn has(Key) -> Bool = Lower::Custom;
        fn delete(Key) -> Bool = Lower::Custom;
        fn clear() -> Void = Lower::Custom;
        fn keys() -> (Iter<Key>) = Lower::Custom;
        fn values() -> (Iter<Val>) = Lower::Custom;
        fn entries() -> (Iter<(Tuple<Key, Val>)>) = Lower::Custom;
    }
}
