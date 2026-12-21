//! `Blob`, from the File API, which WinterTC's Minimum Common API requires.
//!
//! Immutable bytes and a media type, and the two things a program does with
//! one: hand it to `fetch` or a `Response` as a body, and read a body back as
//! one. `blob()` on a message was declared and refused by name for want of
//! this type; it is built now.
//!
//! A blob keeps the parts it was made from rather than one run of them,
//! because that is observable: `blob.stream()` yields one chunk per part, and
//! a blob made of three strings reads back as three chunks. A slice is one
//! part whatever the original was, which is what node answers too.
//!
//! The constructor takes an array whose elements are all strings, all bytes or
//! all blobs. Node's own type allows the three mixed in one array, which is a
//! union this compiler does not have, so a mixed literal is refused where it
//! is written rather than here.

use super::*;

members! {
    "Blob.prototype" {
        prop size() -> Num = Lower::Rt("ts_blob_size", &[Recv]);
        // Lower-cased where every byte is one the standard allows, and empty
        // where any is not. There is no parse and no check that it is a media
        // type at all, which is the standard's own rule.
        prop type() -> Str = Lower::Rt("ts_blob_type", &[Recv]);

        // The three readers. All three answer a promise, which is the
        // standard's shape and is what makes a blob and a body the same thing
        // to a program that reads one.
        fn text() -> (Promise<Str>) = Lower::Rt("ts_blob_text", &[Recv]);
        fn bytes() -> (Promise<Bytes>) = Lower::Rt("ts_blob_bytes", &[Recv]);
        fn arrayBuffer() -> (Promise<ArrayBuffer>) =
            Lower::Rt("ts_blob_array_buffer", &[Recv]);

        // A negative index is relative to the end and anything outside the
        // blob is the nearest edge, which is the standard's clamping. The
        // third argument is the slice's own type, and leaving it off gives the
        // empty string rather than the original's.
        opt0 slice(Num, Num, Str) -> Blob =
            Lower::Rt("ts_blob_slice", &[Recv, AtOr(0, F(0.0)), AtOr(1, F(f64::NAN)),
                                         AtOr(2, Lit::Undef)]);

        fn stream() -> (Stream<Bytes>) = Lower::Rt("ts_blob_stream", &[Recv]);
        // Node 27+: UTF-8 text stream over the blob's bytes (`stream().pipeThrough(new TextDecoderStream())`).
        fn textStream() -> (Stream<Str>) = Lower::Custom(crate::build::lower::blob::text_stream);
    }
}
