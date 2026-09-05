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
    // Each answers whether an unsubscribe removed anything, which is node's
    // answer for that half and is what a subscribe has no use for.
    rt("ts_channel_subscribe", "i32", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_dc_subscribe", "i32", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    // The five sub-channels at once, which is what a tracing channel's own
    // `subscribe` takes: a handler per name, and the answer is whether every
    // name written found one to remove.
    rt("ts_tracing_subscribe", "i32",
       &["ptr", "ptr", "ptr", "ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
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
