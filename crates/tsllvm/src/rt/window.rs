use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_window_open", "double", &["double", "double", "ptr", "double", "double"], Flag::LOOP),
    rt("ts_window_close", "void", &["double"], Flag::LOOP),
    rt("ts_window_is_open", "i32", &["double"], Flag::LOOP),
    rt("ts_window_dimension", "double", &["double", "double"], Flag::LOOP),
    rt("ts_window_flags", "double", &["double"], Flag::LOOP),
    rt("ts_window_backend", "ptr", &["double"], Flag::LOOP),
    rt("ts_window_capabilities", "double", &["double"], Flag::LOOP),
    rt("ts_window_cursor", "ptr", &["double"], Flag::LOOP),
    rt("ts_window_set_cursor", "void", &["double", "ptr"], Flag::LOOP),
    rt("ts_window_monitors", "ptr", &["double", "ptr"], Flag::LOOP),
    rt("ts_window_title", "ptr", &["double"], Flag::LOOP),
    rt("ts_window_set_title", "void", &["double", "ptr"], Flag::LOOP),
    rt("ts_window_action", "void", &["double", "double", "double", "double"], Flag::LOOP),
    rt("ts_window_mode", "ptr", &["double", "double", "i32"], Flag::LOOP),
    rt("ts_window_poll_event", "ptr", &["double", "ptr"], Flag::LOOP),
    rt("ts_window_next_event", "ptr", &["double", "ptr", "ptr"], Flag::LOOP),
    rt("ts_window_next_frame", "ptr", &["double", "ptr", "ptr"], Flag::LOOP),
    rt("ts_window_ref", "void", &["double", "i32"], Flag::LOOP),
    rt("ts_window_text_input", "void", &["double", "i32", "double", "double", "double", "double", "double"], Flag::LOOP),
    rt("ts_window_read_clipboard", "ptr", &["double"], Flag::LOOP),
    rt("ts_window_write_clipboard", "ptr", &["double", "ptr"], Flag::LOOP),
    // The Gamepad API: pads read when the program asks, the way
    // `getGamepads()` updates what it answers.
    rt("ts_window_gamepad_poll", "double", &[], Flag::NOUNWIND),
    rt("ts_window_gamepad_read", "i32", &["double", "ptr"], Flag::NOUNWIND),
    rt("ts_window_gamepad_id", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_window_gamepad_effects", "double", &["double"], Flag::NOUNWIND),
    rt("ts_window_gamepad_rumble", "i32", &["double", "double", "double", "double", "double", "double", "double"], Flag::NOUNWIND),
];
