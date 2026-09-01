//! The Web platform's event objects, which is what `addEventListener` and the
//! `on*` setters hand a listener.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_event_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_type", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_bubbles", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_cancelable", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_default_prevented", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_prevent_default", "void", &["ptr"], Flag::NOUNWIND),
    // Which of `data`'s three is in the box, and the three readers. The switch
    // is the compiler's, in `build::lower::event_obj::data`: it is the side
    // that knows the tags the sum hands its members.
    rt("ts_event_data_kind", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_data_str", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_data_buffer", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_data_blob", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_origin", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_last_id", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_code", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_reason", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_was_clean", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_message", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_error", "ptr", &["ptr"], Flag::NOUNWIND),
];
