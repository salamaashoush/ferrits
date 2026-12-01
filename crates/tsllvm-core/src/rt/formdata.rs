//! FormData entry operations.
use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_formdata_new", "ptr", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_formdata_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_formdata_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_formdata_check_value", "void", &["i32", "i32"], Flag::NONE),
    // The wire form `fetch` sends and `formData()` reads, and the boundary
    // and media type that go with it.
    rt("ts_formdata_boundary", "ptr", &[], Flag::NOUNWIND),
    rt("ts_formdata_encode", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_formdata_content_type", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_formdata_put", "void", &["ptr", "ptr", "ptr", "i32", "ptr", "i32"], Flag::NONE),
    rt("ts_formdata_delete", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_formdata_has", "i32", &["ptr", "ptr"], Flag::NONE),
    rt("ts_formdata_get", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_formdata_get_all", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_formdata_iter", "ptr", &["ptr", "i32", "ptr", "ptr"], Flag::NONE),
];
