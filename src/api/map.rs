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
        fn get(Key) -> (Opt<Val>) = Lower::Custom(crate::build::lower::collection::method);
        // ES2026's upsert pair, which `WeakMap` reaches through this same
        // surface because a weak table is a strong one here. Neither
        // overwrites: a key already there answers what it holds, and only
        // `getOrInsertComputed` leaves its value unbuilt until it knows there
        // is nothing to answer with.
        fn getOrInsert(Key, Val) -> Val =
            Lower::Custom(crate::build::lower::collection::method);
        fn getOrInsertComputed(Key, (Fn(Key) -> Val)) -> Val =
            Lower::Custom(crate::build::lower::collection::method);
        fn set(Key, Val) -> Self = Lower::Custom(crate::build::lower::collection::method);
        fn has(Key) -> Bool = Lower::Custom(crate::build::lower::collection::method);
        fn delete(Key) -> Bool = Lower::Custom(crate::build::lower::collection::method);
        fn clear() -> Void = Lower::Custom(crate::build::lower::collection::method);
        fn keys() -> (Iter<Key>) = Lower::Custom(crate::build::lower::collection::method);
        fn values() -> (Iter<Val>) = Lower::Custom(crate::build::lower::collection::method);
        fn entries() -> (Iter<(Tuple<Key, Val>)>) = Lower::Custom(crate::build::lower::collection::method);
        prop size() -> Num = Lower::Rt("ts_map_size", &[Recv]);
        // The value first and the key second, which is the order every
        // collection's `forEach` uses and the one that surprises a reader who
        // has just written `for (const [k, v] of m)`.
        fn forEach((Fn(Val, Key) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::collection::method);
    }
}
