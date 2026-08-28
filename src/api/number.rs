//! `Number`.
//!
//! The receiver is the only one here that is not a pointer. A `number` may be
//! held as an integer and every helper takes it as a double, so `Recv` widens
//! it rather than each entry saying so.

use super::*;

members! {
    "Number.prototype" {
        opt0 toFixed(Num) -> Str =
            Lower::Rt("ts_num_to_fixed", &[Recv, AtOr(0, F(0.0))]);
        // The radix `toString` takes in JavaScript is not read here, so a call
        // that passes one gets base ten rather than a wrong answer.
        opt0 toString(Num) -> Str = Lower::Rt("ts_num_to_str", &[Recv]);
    }
}
