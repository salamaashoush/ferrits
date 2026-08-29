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
        // The radix is read. Dropping it and answering base ten was a wrong
        // answer wearing a comment that called it a safe one: `(255).toString(16)`
        // is "ff" and was 255.
        opt0 toString(Num) -> Str =
            Lower::Rt("ts_num_to_radix", &[Recv, AtOr(0, F(10.0))]);
    }
}
