//! `TextDecoder` and `TextEncoder`, from the WHATWG Encoding Standard, and the
//! two streams over them.
//!
//! WinterTC's Minimum Common API requires all four, and until they existed
//! nothing here could turn the bytes a socket carries into a string at all.
//! The whole of the decoder is in `runtime/encoding.c`: the label table, the
//! byte-order marks, `fatal`, `ignoreBOM`, and the state a chunked decode
//! carries.
//!
//! Four encodings are decoded, UTF-8, UTF-16LE, UTF-16BE and windows-1252,
//! with every label the standard gives each of them. A label the standard has
//! and this does not decode is refused by name, because node reaches the rest
//! through ICU and answering `shift_jis` wrongly would be worse than saying so.
//!
//! A `TextDecoderStream` is that decoder with the chunked path turned on: a
//! `TransformStream` at run time and not one by name, because it also answers
//! `encoding`, `fatal` and `ignoreBOM`, which are the decoder's own.

use super::*;

members! {
    "TextDecoder.prototype" {
        prop encoding() -> Str = Lower::Rt("ts_coder_encoding", &[Recv]);
        prop fatal() -> Bool = Lower::Rt("ts_coder_fatal", &[Recv]);
        prop ignoreBOM() -> Bool = Lower::Rt("ts_coder_ignore_bom", &[Recv]);

        // A decode with nothing to decode answers the empty string, which is
        // what `decode()` with no argument means. The second argument is
        // `{ stream: true }`, which keeps an incomplete sequence for the next
        // chunk: the flag is read off the literal at the call site, exactly as
        // the constructor's two are, so it is `Custom` rather than a position
        // in the list below.
        opt0 decode(Bytes, Bool) -> Str = Lower::Custom(crate::build::lower::text::decode);

        // Answers `{ read, written }`, which is an object layout the runtime
        // would have to be given.
        fn encodeInto(Str, Bytes) -> Num = Lower::Todo;
    }

    "TextEncoder.prototype" {
        prop encoding() -> Str = Lower::Rt("ts_coder_encoding", &[Recv]);
        fn encode(Str) -> Bytes = Lower::Rt("ts_encode_utf8", &[At(0)]);

        // Answers `{ read, written }`, which is an object layout the runtime
        // would have to be given.
        fn encodeInto(Str, Bytes) -> Num = Lower::Todo;
    }

    // Both halves come off the same object, which is why one line of table
    // serves all three transforms: `In` and `Out` are projections out of the
    // receiver and the encoding streams answer them too.
    "TextDecoderStream.prototype" {
        prop readable() -> (Stream<Out>) =
            Lower::Rt("ts_transform_readable", &[Recv]);
        prop writable() -> (Sink<In>) = Lower::Rt("ts_transform_writable", &[Recv]);
        prop encoding() -> Str = Lower::Rt("ts_transform_encoding", &[Recv]);
        prop fatal() -> Bool = Lower::Rt("ts_transform_fatal", &[Recv]);
        prop ignoreBOM() -> Bool = Lower::Rt("ts_transform_ignore_bom", &[Recv]);
    }

    "TextEncoderStream.prototype" {
        prop readable() -> (Stream<Out>) =
            Lower::Rt("ts_transform_readable", &[Recv]);
        prop writable() -> (Sink<In>) = Lower::Rt("ts_transform_writable", &[Recv]);
        prop encoding() -> Str = Lower::Rt("ts_transform_encoding", &[Recv]);
    }
}
