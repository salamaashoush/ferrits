//! `console` and the `util.inspect` behind it.

use super::{Flag, Rt, f, rt, Own};

pub(super) static MEMBERS: &[Rt] = &[
    // `util.inspect`, as a stack of frames the compiler drives. The walk is
    // emitted from the static type and the widths are measured here, which is
    // the split `runtime/inspect.c` opens with.
    rt("ts_ins_begin", "void", &["i32"], Flag::NOUNWIND),
    rt("ts_ins_deep", "i32", &[], Flag::NOUNWIND),
    rt("ts_ins_limit", "i32", &["i32"], Flag::NOUNWIND),
    rt("ts_ins_show_hidden", "i32", &["i32"], Flag::NOUNWIND),
    rt("ts_ins_hidden", "i32", &[], Flag::NOUNWIND),
    rt("ts_ins_base", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_ins_more", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_ins_key", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_hidden_key", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_stack", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_error_inspect_header", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_fn_inspect", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_fn_inspect_brief", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_fn_name", "ptr", &["ptr"], Flag::NOUNWIND).own(Own::UNTOUCHED),
    rt("ts_fn_length", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_fn_prototype_kind", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_fn_tag", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_next_ref", "double", &[], Flag::NOUNWIND),
    rt("ts_ins_pre", "void", &["ptr"], Flag::NOUNWIND),
    // The same prefix, decided by the table rather than by the type: a
    // `Record` made without a prototype prints one and an ordinary one does
    // not, and nothing in the type says which.
    rt("ts_ins_null_proto", "void", &["ptr"], Flag::NOUNWIND),
    // The same prefix where the layout says so rather than the table, which is
    // what a `SELECT`'s row is: the shape carries the flag, so there is
    // nothing to ask at run time.
    rt("ts_ins_null_proto_layout", "void", &[], Flag::NOUNWIND),
    // The class name in front of the brace, for a builtin object printed as
    // one: `Blob { size: 3, type: '' }`.
    rt("ts_ins_brace", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_arrow", "void", &[], Flag::NOUNWIND),
    rt("ts_ins_str", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_word", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_num", "void", &["double"], Flag::NOUNWIND),
    rt("ts_ins_int", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_ins_bool", "void", &["i32"], Flag::NOUNWIND),
    rt("ts_ins_end", "void", &[], Flag::NOUNWIND),
    rt("ts_ins_response", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_headers", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_params", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_stream", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_take", "ptr", &[], Flag::NOUNWIND),
    // `console.table` inspects each cell with no line-break budget, which is
    // node's `breakLength: Infinity` for that call.
    rt("ts_ins_flat", "void", &["i32"], Flag::NOUNWIND),
    // `assert` inspects with `compact: false` and `sorted: true`, so that the
    // line diff under a failure has one field to a line and does not read two
    // objects written in different orders as different.
    rt("ts_ins_expand", "void", &["i32"], Flag::NOUNWIND),
    // The table itself: the compiler names the columns, having the shape of
    // the rows, and this measures and draws.
    rt("ts_table_begin", "void", &[], Flag::NOUNWIND),
    rt("ts_table_col", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_table_row", "void", &[], Flag::NOUNWIND),
    rt("ts_table_index", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_table_cell", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_table_named", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_table_end", "ptr", &[], Flag::NOUNWIND),
    // The rest of `console`. The group indentation is written by `begin`, so
    // these only move the counter; `count` and the timers keep a label table.
    // The standard descriptors, as the stream objects node has. `isTTY`,
    // `columns` and `rows` answer a pointer because node's are absent rather
    // than false when the descriptor is not a terminal: the property lives on
    // `tty.WriteStream` and a redirected descriptor is a `Socket`.
    rt("ts_stdio", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_stdio_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_write", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_stdio_write_then", "i32", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stdio_on_error", "void", &["ptr", "ptr", "double", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stdio_write_bytes", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_stdio_fd", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_is_tty", "ptr", &["ptr"], Flag::NOUNWIND),
    // A stream over a descriptor the program opened. It refuses one that is
    // not a terminal, which is what node does and why this can throw. The
    // flag says it was opened as a `ReadStream`.
    rt("ts_tty_open", "ptr", &["double", "i32"], Flag::NONE),
    rt("ts_stdio_set_raw", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_stdio_is_raw", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_columns", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_rows", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_color_depth", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_has_colors", "i32", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_stdio_end", "void", &["ptr"], Flag::NOUNWIND),
    // `new Console(out, err)`, and the bracket a method on one runs inside.
    rt("ts_console_new", "ptr", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_console_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_bind", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_unbind", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_group", "void", &[], Flag::NOUNWIND),
    rt("ts_console_group_end", "void", &[], Flag::NOUNWIND),
    rt("ts_console_indent_width", "void", &["double"], Flag::NOUNWIND),
    rt("ts_console_count", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_count_reset", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_time", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_time_end", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_time_log", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_console_clear", "void", &[], Flag::NOUNWIND),
    // The substituted pieces of a format string, which owe no separator.
    // `util.format`, which is the console walk with the sink swapped for a
    // buffer rather than a second implementation of the same pieces.
    rt("ts_fmt_begin", "void", &[], Flag::NOUNWIND),
    rt("ts_fmt_start", "void", &["double"], Flag::NONE),
    rt("ts_fmt_next", "double", &[], Flag::NOUNWIND),
    rt("ts_fmt_next_str", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_fmt_close", "void", &[], Flag::NOUNWIND),
    rt("ts_fmt_end", "ptr", &[], Flag::NOUNWIND),
    rt("ts_log_raw", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_log_raw_num", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_raw_int", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_raw_float", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_raw_i64", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_log_raw_bool", "void", &["i32"], Flag::NOUNWIND),
    rt("ts_log_begin", "void", &[], Flag::NOUNWIND).own(Own::UNTOUCHED),
    rt("ts_log_end", "void", &[], Flag::NOUNWIND).own(Own::UNTOUCHED),
    rt("ts_log_str", "void", &["ptr"], Flag::NOUNWIND).own(Own::UNTOUCHED),
    rt("ts_log_num", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_int", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_log_bool", "void", &["i32"], Flag::NOUNWIND),
];
