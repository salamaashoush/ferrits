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
        // What is decoded is any buffer source, an `ArrayBuffer` as well as a
        // view of one, which the rule beside it holds the argument to.
        opt0 decode(_, Bool) -> _ from decode_ty = Lower::Custom(crate::build::lower::text::decode);
    }

    "TextEncoder.prototype" {
        prop encoding() -> Str = Lower::Rt("ts_coder_encoding", &[Recv]);
        fn encode(Str) -> Bytes = Lower::Rt("ts_encode_utf8", &[At(0)]);

        // The same encode into a buffer the caller owns, answering how much of
        // the source it took and how many bytes it wrote. `read` counts UTF-16
        // code units, so an astral code point counts two where it writes four
        // bytes, and a code point that does not fit whole is not written at
        // all: the destination never holds half a character.
        //
        // This used to be declared on `TextDecoder` as well, which has no such
        // member under node, and refused on both for an object layout the
        // runtime cannot be given. It can: `Ops` and `src/api/record.rs` are
        // that mechanism and `statfsSync` has used it all along.
        fn encodeInto(Str, Bytes) -> _ from encode_into_ty =
            Lower::Rt("ts_encode_into", &[At(0), At(1)]);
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

/// Whether a value is a buffer source, which is what `decode` takes: an
/// `ArrayBuffer` or a `SharedArrayBuffer`, or a typed array or a `DataView`
/// over one.
pub(crate) fn buffer_source(t: &Ty) -> bool {
    matches!(t, Ty::ArrayBuffer | Ty::SharedArrayBuffer | Ty::TypedArray(_) | Ty::DataView)
}

fn decode_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(given) = r.args().first().cloned() else { return Ok(Ty::Str) };
    let held = given.inner().clone();
    let members = r.tagged_members(&held).unwrap_or_else(|| vec![held]);
    if members.iter().all(|m| r.buffer_source(m) || matches!(m, Ty::Undef)) {
        return Ok(Ty::Str);
    }
    Err(format!("`TextDecoder.decode` takes an `ArrayBuffer` or a view of one, and this is a `{given}`"))
}

/// `{ read, written }`, which is a layout rather than a type the table can
/// spell.
fn encode_into_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    super::record::ty(r, "EncodeInto")
}
