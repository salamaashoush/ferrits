//! `BigInt`, none of which exists.
//!
//! A bigint is a second numeric type with its own literals, its own operators
//! and no implicit conversion to `number`. That is a representation decision
//! before it is a surface, so nothing here is a small addition.

use super::*;

members! {
    "BigInt" {
        fn asIntN(Num, Num) -> Num = Lower::Todo;
        fn asUintN(Num, Num) -> Num = Lower::Todo;
    }
}
