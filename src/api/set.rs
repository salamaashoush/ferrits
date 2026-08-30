//! `Set`. The same object as a `Map` at run time, with the value being the
//! key, which is why `entries` answers a pair of the same type twice.
//!
//! The seven operations at the bottom are the 2025 standard's. Each answers a
//! new set, and the order of the answer is not always the receiver's:
//! `intersection` walks whichever of the two is smaller, which the standard
//! says and node does, so `a.intersection(b)` reads in `b`'s order when `b` is
//! the shorter. `runtime/collections.c` is where that lives.
//!
//! The standard takes a "set-like" object, which is anything with `size`,
//! `has` and `keys`. What is accepted here is a `Set`, because a set-like
//! whose element type nothing can see would answer a set of the wrong type
//! rather than an error.

use super::*;

members! {
    "Set.prototype" {
        fn add(Elem) -> Self = Lower::Custom(crate::build::lower::collection::method);
        fn has(Elem) -> Bool = Lower::Custom(crate::build::lower::collection::method);
        fn delete(Elem) -> Bool = Lower::Custom(crate::build::lower::collection::method);
        fn clear() -> Void = Lower::Custom(crate::build::lower::collection::method);
        fn keys() -> (Iter<Elem>) = Lower::Custom(crate::build::lower::collection::method);
        fn values() -> (Iter<Elem>) = Lower::Custom(crate::build::lower::collection::method);
        fn entries() -> (Iter<(Tuple<Elem, Elem>)>) = Lower::Custom(crate::build::lower::collection::method);
        prop size() -> Num = Lower::Rt("ts_map_size", &[Recv]);
        // The callback is handed the element twice, which is what a `Set`'s
        // `forEach` does: the standard gives every collection the same
        // `(value, key, collection)` shape and a set's key is its value.
        fn forEach((Fn(Elem, Elem) -> Void)) -> Void =
            Lower::Custom(crate::build::lower::collection::method);

        fn union(Self) -> Self = Lower::Rt("ts_set_union", &[Recv, At(0)]);
        fn intersection(Self) -> Self = Lower::Rt("ts_set_intersection", &[Recv, At(0)]);
        fn difference(Self) -> Self = Lower::Rt("ts_set_difference", &[Recv, At(0)]);
        fn symmetricDifference(Self) -> Self =
            Lower::Rt("ts_set_symmetric_difference", &[Recv, At(0)]);
        fn isSubsetOf(Self) -> Bool = Lower::Rt("ts_set_is_subset_of", &[Recv, At(0)]);
        fn isSupersetOf(Self) -> Bool = Lower::Rt("ts_set_is_superset_of", &[Recv, At(0)]);
        fn isDisjointFrom(Self) -> Bool = Lower::Rt("ts_set_is_disjoint_from", &[Recv, At(0)]);
    }
}
