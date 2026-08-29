//! `TextDecoder` and `TextEncoder`, from the WHATWG Encoding Standard.
//!
//! WinterTC's Minimum Common API requires both, and until they existed nothing
//! here could turn the bytes a socket carries into a string at all. The whole
//! of the decoder is in `runtime/encoding.c`: the label table, the byte-order
//! marks, `fatal`, `ignoreBOM`, and the state a chunked decode carries.
//!
//! Four encodings are decoded, UTF-8, UTF-16LE, UTF-16BE and windows-1252,
//! with every label the standard gives each of them. A label the standard has
//! and this does not decode is refused by name, because node reaches the rest
//! through ICU and answering `shift_jis` wrongly would be worse than saying so.

use super::*;

members! {
    "TextDecoder.prototype" {
        prop encoding() -> Str = Lower::Rt("ts_coder_encoding", &[Recv]);
        prop fatal() -> Bool = Lower::Rt("ts_coder_fatal", &[Recv]);
        prop ignoreBOM() -> Bool = Lower::Rt("ts_coder_ignore_bom", &[Recv]);

        // A decode with nothing to decode answers the empty string, which is
        // what `decode()` with no argument means.
        opt0 decode(Bytes) -> Str =
            Lower::Rt("ts_decoder_decode", &[Recv, AtOr(0, U), Const(B(false))]);

        // `decode(bytes, { stream: true })`, which keeps an incomplete
        // sequence for the next chunk. The runtime does it and this cannot ask
        // for it yet: the option is an object literal in argument position,
        // and the table has no way to spell one. `runtime/tests/encoding_test.c`
        // is what holds the behaviour meanwhile.
        fn decodeStream(Bytes, Bool) -> Str = Lower::Todo;
    }

    "TextEncoder.prototype" {
        prop encoding() -> Str = Lower::Rt("ts_coder_encoding", &[Recv]);
        fn encode(Str) -> Bytes = Lower::Rt("ts_encode_utf8", &[At(0)]);

        // Answers `{ read, written }`, which is an object layout the runtime
        // would have to be given.
        fn encodeInto(Str, Bytes) -> Num = Lower::Todo;
    }
}
