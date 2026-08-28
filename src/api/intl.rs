//! `Intl`, which needs a locale database.
//!
//! ICU4X through its C interface is the answer rather than ICU4C: the data is
//! a blob you choose and the binary is much smaller for it.

use super::*;

members! {
    "Intl" {
        opt0 getCanonicalLocales(Str) -> [Str] = Lower::Todo;
    }

    "Intl.NumberFormat.prototype" {
        fn format(Num) -> Str = Lower::Todo;
    }

    "Intl.DateTimeFormat.prototype" {
        fn format(Num) -> Str = Lower::Todo;
    }

    "Intl.Collator.prototype" {
        fn compare(Str, Str) -> Num = Lower::Todo;
    }
}
