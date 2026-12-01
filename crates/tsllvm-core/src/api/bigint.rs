//! `BigInt`: the two statics, which are the only place a `bigint` has a width.
//!
//! Everything else about the type is operators and literals rather than a
//! surface, which is why this file is two lines: `runtime/bigint.c` is where
//! the type actually is.

use super::*;

/// `valueOf` answers the receiver, whose type is the only thing that says
/// what the call is worth. `_` in the signature is what makes the row read
/// that way rather than naming one of the two surfaces here.
fn recv_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    Ok(r.recv().clone())
}

members! {
    // A boolean is one machine bit here, so neither of these is a lookup on a
    // wrapper object: `toString` is the two literal strings and `valueOf` is
    // the bit itself, which is what `Ret::recv` answers and what makes the
    // call fold away.
    "Boolean.prototype" {
        fn toString() -> Str = Lower::Rt("ts_bool_to_str", &[Recv]);
        fn valueOf() -> Bool = Lower::Custom(crate::build::lower::number::identity);
    }

    "BigInt.prototype" {
        // The radix is read rather than dropped, which is the mistake
        // `Number.prototype.toString` records beside its own line.
        opt0 toString(Num) -> Str =
            Lower::Rt("ts_bigint_to_radix", &[Recv, AtOr(0, F(10.0))]);
        fn valueOf() -> _ from recv_ty =
            Lower::Custom(crate::build::lower::number::identity);
        opt0 toLocaleString(Str, Opts) -> Str = Lower::Refused(
            "it groups the digits of a value a double cannot hold, and the formatter here \
             takes one; `Number.prototype.toLocaleString` is the built half and is exact \
             below 2^53"
        );
    }

    "BigInt" {
        // The bits argument comes first, which is node's order and not the
        // one a reader guesses: `BigInt.asIntN(8, 255n)` is `-1n`.
        fn asIntN(Num, BigInt) -> BigInt =
            Lower::Custom(crate::build::lower::bigint::truncate);
        fn asUintN(Num, BigInt) -> BigInt =
            Lower::Custom(crate::build::lower::bigint::truncate);
    }
}
