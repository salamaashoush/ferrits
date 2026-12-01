//! `Blob`, from the File API.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Three constructors rather than one that inspects what it was given: the
    // compiler knows which of the three element types the array holds at the
    // call, and the runtime would have to be told.
    rt("ts_blob_from_strings", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_blob_from_bytes", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_blob_from_blobs", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_blob_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_blob_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_blob_size", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_blob_tag", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_blob_type", "ptr", &["ptr"], Flag::NOUNWIND),
    // The bytes are already here, so the three readers settle their promise
    // before they return and none of them leaves work on the loop.
    rt("ts_blob_text", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_blob_bytes", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_blob_array_buffer", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_blob_slice", "ptr", &["ptr", "double", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_blob_stream", "ptr", &["ptr"], Flag::NOUNWIND),
    // A `File`, which is a blob with a name and a modification time. The same
    // three constructors with the two extra fields, and the two readers for
    // them; everything else about one is the blob's above.
    rt("ts_file_from_strings", "ptr", &["ptr", "ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_file_from_bytes", "ptr", &["ptr", "ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_file_from_blobs", "ptr", &["ptr", "ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_file_name", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_file_last_modified", "double", &["ptr"], Flag::NOUNWIND),
];
