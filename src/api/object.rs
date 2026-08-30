//! `Object`, the constructor's statics. There is no `Object.prototype` here:
//! a structural object has no methods of its own in this subset.

use super::*;

members! {
    "Object" {
        // The property order these three agree on is the layout order, which
        // is what `for...in` walks too.
        fn keys(Str) -> [Str] = Lower::Custom(crate::build::lower::object::statik);
        fn values(Str) -> [Str] = Lower::Custom(crate::build::lower::object::statik);
        fn entries(Str) -> [(Tuple<Str, Str>)] = Lower::Custom(crate::build::lower::object::statik);

        fn assign(Str, Str) -> Str = Lower::Todo;
        fn freeze(Str) -> Str = Lower::Todo;
        fn isFrozen(Str) -> Bool = Lower::Todo;
        fn fromEntries([(Tuple<Str, Str>)]) -> Str = Lower::Todo;
        fn create(Str) -> Str = Lower::Todo;
        fn hasOwn(Str, Str) -> Bool = Lower::Todo;
        fn getPrototypeOf(Str) -> Str = Lower::Todo;
        fn defineProperty(Str, Str, Str) -> Str = Lower::Todo;
    }
}
