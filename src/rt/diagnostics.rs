//! `node:diagnostics_channel`, which is a listener list under a name.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Interned by name, so the same name is the same object and the counting
    // pair moves a count that never reaches zero.
    rt("ts_channel_get", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_channel_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_channel_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_channel_name", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_channel_has_subscribers", "i32", &["ptr"], Flag::NOUNWIND),
    // A publish calls whatever the program subscribed, so it is the one member
    // here that can unwind.
    rt("ts_channel_publish", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_channel_subscribe", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_dc_subscribe", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_dc_has_subscribers", "i32", &["ptr"], Flag::NOUNWIND),

    rt("ts_tracing_get", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_start", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_end", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_async_start", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_async_end", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_error", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_tracing_has_subscribers", "i32", &["ptr"], Flag::NOUNWIND),
];
