//! `Set`. The same object as a `Map` at run time, with the value being the
//! key, which is why `entries` answers a pair of the same type twice.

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
    }
}
