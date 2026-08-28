//! `Set`. The same object as a `Map` at run time, with the value being the
//! key, which is why `entries` answers a pair of the same type twice.

use super::*;

members! {
    "Set.prototype" {
        fn add(Elem) -> Self = Lower::Custom;
        fn has(Elem) -> Bool = Lower::Custom;
        fn delete(Elem) -> Bool = Lower::Custom;
        fn clear() -> Void = Lower::Custom;
        fn keys() -> (Iter<Elem>) = Lower::Custom;
        fn values() -> (Iter<Elem>) = Lower::Custom;
        fn entries() -> (Iter<(Tuple<Elem, Elem>)>) = Lower::Custom;
    }
}
