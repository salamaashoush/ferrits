//! `File`, from the File API: a `Blob` with a name and a modification time.
//!
//! The bytes, the media type, the three readers, the slice and the stream are
//! all the blob's, and `runtime/blob.c` holds one object for both. What is
//! here is the two members a blob does not have and the ones it does, written
//! out again because a surface is a list rather than a chain: there is no
//! prototype here to inherit through, and a `File` reaching `Blob.prototype`
//! by name would make `blob.name` a thing too.
//!
//! That a `File` is assignable to a `Blob` is the other half of the same fact
//! and lives in `compatible`: everything that takes a blob takes a file, which
//! is what `new Blob([file])` and a `fetch` body both rest on.

use super::*;

members! {
    "File.prototype" {
        // The two that are a file's own.
        prop name() -> Str = Lower::Rt("ts_file_name", &[Recv]);
        prop lastModified() -> Num = Lower::Rt("ts_file_last_modified", &[Recv]);

        // And the blob's, over the same object.
        prop size() -> Num = Lower::Rt("ts_blob_size", &[Recv]);
        prop type() -> Str = Lower::Rt("ts_blob_type", &[Recv]);

        fn text() -> (Promise<Str>) = Lower::Rt("ts_blob_text", &[Recv]);
        fn bytes() -> (Promise<Bytes>) = Lower::Rt("ts_blob_bytes", &[Recv]);
        fn arrayBuffer() -> (Promise<ArrayBuffer>) =
            Lower::Rt("ts_blob_array_buffer", &[Recv]);

        // A slice of a file is a `Blob` and not a file, which is the
        // standard's answer: the name and the time belong to the whole.
        opt0 slice(Num, Num, Str) -> Blob =
            Lower::Rt("ts_blob_slice", &[Recv, AtOr(0, F(0.0)), AtOr(1, F(f64::NAN)),
                                         AtOr(2, Lit::Undef)]);

        fn stream() -> (Stream<Bytes>) = Lower::Rt("ts_blob_stream", &[Recv]);
    }
}
