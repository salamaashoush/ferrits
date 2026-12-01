//! `node:readline`.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Everything that can leave a descriptor registered carries `LOOP`: a
    // program awaiting a line has nothing else keeping the loop alive, and
    // without the flag the emitter leaves `ts_run_loop` out and the program
    // exits before the line arrives.
    rt("ts_readline_new", "ptr", &["ptr", "ptr", "i32", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_question", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_step", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_step_done", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_readline_close", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_pause", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_resume", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_prompt", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_set_prompt", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_readline_get_prompt", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_readline_write", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // The emitter, the listener, which of `on`/`once`/`off` it is, and the
    // counting pair for what the listener is handed. The fourth is what every
    // event helper takes, whether it uses it or not.
    rt("ts_readline_on_line", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_on_close", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readline_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_readline_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_readline_cursor_to", "void", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_readline_move_cursor", "void", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_readline_clear_line", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_readline_clear_screen_down", "void", &["ptr"], Flag::NOUNWIND),
];
