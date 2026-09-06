//! `Symbol`, whose values are unique and whose identity is the pointer.
//!
//! A symbol carries no data a program can read but its description, which is
//! a label rather than a key: every property key here is a string, so a
//! symbol never names one and the well-known symbols stay the spellings the
//! specification gives iteration and disposal.

use super::*;

members! {
    "Symbol" {
        // The one place two symbols are the same one. Everything else about
        // the type is that they are not.
        fn r#for(Str) -> Symbol = Lower::Rt("ts_symbol_for", &[Arg::At(0)]);
        fn keyFor(Symbol) -> (Opt<Str>) = Lower::Rt("ts_symbol_key_for", &[Arg::At(0)]);
    }
    "Symbol.prototype" {
        prop description() -> (Opt<Str>) =
            Lower::Rt("ts_symbol_description", &[Arg::Recv]);
        fn toString() -> Str = Lower::Rt("ts_symbol_to_string", &[Arg::Recv]);
    }
}
