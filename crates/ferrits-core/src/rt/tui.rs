//! `ferrits:tui`, over termbox2.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The four that can throw, which is where a program can do something about
    // the failure: the terminal would not open, the frame would not write, a
    // mode was refused, the read failed for a reason that was not a signal.
    rt("ts_tui_init", "void", &[], Flag::NONE),
    rt("ts_tui_present", "void", &[], Flag::NONE),
    rt("ts_tui_set_output_mode", "void", &["ptr"], Flag::NONE),
    rt("ts_tui_set_input_mode", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_tui_poll_event", "ptr", &["ptr"], Flag::NONE),
    rt("ts_tui_peek_event", "ptr", &["double", "ptr"], Flag::NONE),
    // The drawing calls, which cannot. Out of bounds is clipped and an
    // uninitialised terminal draws nothing, so there is no landing pad on the
    // path a frame actually takes.
    rt("ts_tui_shutdown", "void", &[], Flag::NOUNWIND),
    rt("ts_tui_width", "double", &[], Flag::NOUNWIND),
    rt("ts_tui_height", "double", &[], Flag::NOUNWIND),
    rt("ts_tui_clear", "void", &[], Flag::NOUNWIND),
    rt("ts_tui_set_cell", "void", &["double", "double", "ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_tui_print", "double", &["double", "double", "double", "double", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_tui_width_of", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_tui_graphemes", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_tui_restyle", "void", &["double", "double", "double", "double", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_tui_fill_rect", "void", &["double", "double", "double", "double", "ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_tui_set_cell_code", "void", &["double", "double", "double", "double", "double"], Flag::NOUNWIND),
    rt("ts_tui_invalidate", "void", &[], Flag::NOUNWIND),
    rt("ts_tui_set_cursor", "void", &["double", "double"], Flag::NOUNWIND),
    rt("ts_tui_hide_cursor", "void", &[], Flag::NOUNWIND),
    rt("ts_tui_set_cursor_style", "void", &["ptr"], Flag::NOUNWIND),
];
