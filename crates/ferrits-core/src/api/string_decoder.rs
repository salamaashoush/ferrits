//! `node:string_decoder`, which is node's own and predates the Encoding
//! Standard.
//!
//! A `TextDecoder` with `{ stream: true }` is the same idea and is not the
//! same surface: node's label set is its own, its `latin1` is ISO-8859-1
//! rather than the windows-1252 the standard's label table sends it to, `hex`
//! and `base64` are encodings here where the standard has none, and `end`
//! drops a trailing half code unit where the standard replaces it. So the
//! decoders are shared, in `runtime/encoding.c`, and the surface is not.
//!
//! It is one runtime object under three types, which is why the counting pair
//! in `ty::BUILTINS` is the coder's: what a `StringDecoder` holds is a label
//! and at most three bytes of an incomplete sequence, exactly as the other two
//! do.

use super::*;

members! {
    "StringDecoder.prototype" {
        // Node keeps this as an own property, so `Object.keys(d)` answers
        // `[ 'encoding' ]`. Here it is a member like any other, which reads
        // the same and prints the same.
        prop encoding() -> Str = Lower::Rt("ts_strdec_encoding", &[Recv]);
        prop lastChar() -> Bytes = Lower::Rt("ts_strdec_last_char", &[Recv]);
        prop lastNeed() -> Num = Lower::Rt("ts_strdec_last_need", &[Recv]);
        prop lastTotal() -> Num = Lower::Rt("ts_strdec_last_total", &[Recv]);
        fn write(Bytes) -> Str = Lower::Rt("ts_strdec_write", &[Recv, At(0)]);
        // The bytes are optional: `end()` flushes what is held and `end(b)` is
        // a last `write` and then the flush.
        opt0 end(Bytes) -> Str =
            Lower::Rt("ts_strdec_end", &[Recv, AtOr(0, Lit::Undef)]);
        opt1 text(Bytes, Num) -> Str =
            Lower::Rt("ts_strdec_text", &[Recv, At(0), AtOr(1, F(0.0))]);
    }
}
