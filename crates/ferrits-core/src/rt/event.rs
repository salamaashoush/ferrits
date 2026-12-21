//! The Web platform's event objects, which is what `addEventListener` and the
//! `on*` setters hand a listener, and the `EventTarget` they are dispatched
//! at.

use super::{Flag, Rt, f, rt, Own};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_event_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_type", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_bubbles", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_cancelable", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_default_prevented", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_prevent_default", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_get_cancel_bubble", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_set_cancel_bubble", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_event_get_return_value", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_set_return_value", "void", &["ptr", "i32"], Flag::NOUNWIND),
    // The five the dispatch window and the constructor decide. `stopPropagation`
    // is a no-op here and is still a member, because a program that calls one
    // and gets a refusal has to be rewritten for nothing: there is no tree, so
    // the walk it would have stopped does not exist.
    rt("ts_event_time_stamp", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_phase_of", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_is_trusted", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_composed", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_stop_propagation", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_stop_immediate", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_target", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_current_target", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_composed_path", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_source", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_ports", "ptr", &["ptr"], Flag::NOUNWIND),
    // Which of `data`'s three is in the box, and the three readers. The switch
    // is the compiler's, in `build::lower::event_obj::data`: it is the side
    // that knows the tags the sum hands its members.
    rt("ts_event_data_kind", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_data_str", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_data_buffer", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_data_blob", "ptr", &["ptr"], Flag::NOUNWIND),
    // A port's, which is the `unknown` cell the message crossed as.
    rt("ts_event_data_value", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_origin", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_last_id", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_code", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_reason", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_was_clean", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_message", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_filename", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_lineno", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_colno", "double", &["ptr"], Flag::NOUNWIND),
    // Each answers an `unknown`, so a program that reaches one has to hand the
    // runtime that encoding first: `Flag::UNKNOWN` is what says so.
    rt("ts_event_error", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_event_detail", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::UNKNOWN)),
    // Which of the five surfaces an event is. One `TsEvent` serves all of
    // them, so a listener an `EventTarget` handed an `Event` has no other way
    // to ask, and `instanceof` is where it does.
    rt("ts_event_is_message", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_is_close", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_is_error", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_event_is_custom", "i32", &["ptr"], Flag::NOUNWIND),
    // The two a program constructs itself. `bubbles` and `cancelable` are
    // stored rather than answered constant, `preventDefault` doing nothing
    // without the second and `dispatchEvent` answering whether it did.
    rt("ts_event_new", "ptr", &["ptr", "i32", "i32", "i32"], Flag::NOUNWIND).own(Own::UNTOUCHED),
    rt("ts_custom_event_new", "ptr", &["ptr", "i32", "i32", "i32", "ptr"],
       f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_error_event_new", "ptr",
       &["ptr", "i32", "i32", "i32", "ptr", "ptr", "double", "double", "ptr"],
       f(Flag::NOUNWIND, Flag::UNKNOWN)),
    rt("ts_close_event_new", "ptr",
       &["ptr", "i32", "i32", "i32", "i32", "double", "ptr"],
       Flag::NOUNWIND),
    rt("ts_message_event_new", "ptr",
       &["ptr", "i32", "i32", "i32", "i64", "ptr", "ptr", "ptr", "ptr", "ptr", "ptr"],
       f(Flag::NOUNWIND, Flag::UNKNOWN)),
    // A program's own `class X extends Event`: the event before its
    // constructor runs, and what `super(type, options)` makes of it.
    rt("ts_event_blank", "ptr", &[], Flag::NOUNWIND),
    rt("ts_event_init", "void", &["ptr", "ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
    // The subclass's own fields, handed to the value they extend.
    rt("ts_native_attach", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // The open-set emitter. `dispatchEvent` calls the program's listeners, so
    // it is the one here that can unwind.
    rt("ts_target_new", "ptr", &[], Flag::NOUNWIND),
    rt("ts_target_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_target_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_target_add", "void", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_target_remove", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_target_dispatch", "i32", &["ptr", "ptr"], Flag::NONE),
];
