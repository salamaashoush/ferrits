//! `Symbol`, whose values are unique and whose identity is the pointer.

use super::*;

members! {
    "Symbol" {
        prop asyncIterator() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(0))]);
        prop hasInstance() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(1))]);
        prop isConcatSpreadable() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(2))]);
        prop iterator() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(3))]);
        prop r#match() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(4))]);
        prop matchAll() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(5))]);
        prop replace() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(6))]);
        prop search() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(7))]);
        prop species() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(8))]);
        prop split() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(9))]);
        prop toPrimitive() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(10))]);
        prop toStringTag() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(11))]);
        prop unscopables() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(12))]);
        prop dispose() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(13))]);
        prop asyncDispose() -> Symbol = Lower::Rt("ts_symbol_well_known", &[Const(I(14))]);
        fn r#for(Str) -> Symbol = Lower::Rt("ts_symbol_for", &[Arg::At(0)]);
        fn keyFor(Symbol) -> (Opt<Str>) = Lower::Rt("ts_symbol_key_for", &[Arg::At(0)]);
    }
    "Symbol.prototype" {
        prop description() -> (Opt<Str>) =
            Lower::Rt("ts_symbol_description", &[Arg::Recv]);
        fn toString() -> Str = Lower::Rt("ts_symbol_to_string", &[Arg::Recv]);
        fn valueOf() -> Symbol = Lower::Custom(crate::build::lower::number::identity);
    }
}
