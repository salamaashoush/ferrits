//! The runtime's C surface, as the compiler sees it.
//!
//! One table so the MIR builder, the emitter and the `declare` lines cannot
//! disagree about a signature. Getting one wrong produces IR that verifies and
//! then miscompiles, which is the reason this is a table and not a hundred
//! format strings.

#![allow(dead_code)]

use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Flag(u8);

impl Flag {
    pub const NONE: Flag = Flag(0);
    pub const NOUNWIND: Flag = Flag(1);
    pub const NORETURN: Flag = Flag(2);
    pub const RETURNS_TWICE: Flag = Flag(4);
    pub const COLD: Flag = Flag(8);

    pub fn has(self, f: Flag) -> bool {
        self.0 & f.0 != 0
    }
}

/// `BitOr` is not usable in a static, so flags combine through this.
const fn f(a: Flag, b: Flag) -> Flag {
    Flag(a.0 | b.0)
}
const fn f3(a: Flag, b: Flag, c: Flag) -> Flag {
    Flag(a.0 | b.0 | c.0)
}

pub struct Rt {
    pub name: &'static str,
    pub ret: &'static str,
    pub params: &'static [&'static str],
    pub flags: Flag,
}

const fn rt(
    name: &'static str,
    ret: &'static str,
    params: &'static [&'static str],
    flags: Flag,
) -> Rt {
    Rt { name, ret, params, flags }
}

/// Whether a call to this helper can throw, which decides if it needs an
/// unwind edge in the MIR.
impl Rt {
    pub fn unwinds(&self) -> bool {
        !self.flags.has(Flag::NOUNWIND) && !self.flags.has(Flag::NORETURN)
    }
}

pub static RUNTIME: &[Rt] = &[
    // Reference counting. Neither can throw, and neither takes ownership of
    // anything beyond the count it adjusts.
    rt("ts_str_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_obj_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_closure_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_box_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_obj_release", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_free", "void", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_alloc", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_str_concat", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_eq", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_num_to_str", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_int_to_str", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_bool_to_str", "ptr", &["i32"], Flag::NOUNWIND),
    rt("ts_array_new", "ptr", &["i64", "i64", "ptr"], Flag::NOUNWIND),
    rt("ts_array_ensure", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_array_push_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_oob", "void", &["i64", "i64"], f3(Flag::NORETURN, Flag::COLD, Flag::NOUNWIND)),
    rt("ts_now_ms", "i64", &[], Flag::NOUNWIND),
    rt("ts_handler_push", "ptr", &[], Flag::NOUNWIND),
    rt("ts_handler_pop", "void", &[], Flag::NOUNWIND),
    rt("ts_current_exc", "ptr", &[], Flag::NOUNWIND),
    rt("ts_throw", "void", &["ptr"], f(Flag::NORETURN, Flag::NOUNWIND)),
    rt("_setjmp", "i32", &["ptr"], Flag::RETURNS_TWICE),
    rt("ts_str_slice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_substring", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_index_of", "double", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_last_index_of", "double", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_starts_with", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_ends_with", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_includes", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_upper", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_lower", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_trim", "ptr", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_str_repeat", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_pad", "ptr", &["ptr", "double", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_str_replace", "ptr", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_str_char_code_at", "double", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_char_at", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_cmp", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_u16_len", "i64", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_chars", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_to_num", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_parse_int", "double", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_parse_float", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_split", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_str_new_lit", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_num_to_fixed", "ptr", &["double", "double"], Flag::NOUNWIND),
    rt("ts_array_join", "ptr", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_array_slice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_array_concat", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_array_reverse", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_pop_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_shift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_unshift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_sort", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_map_new", "ptr", &["i32", "ptr"], Flag::NOUNWIND),
    rt("ts_map_slot", "ptr", &["ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_map_insert", "ptr", &["ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_map_delete", "i32", &["ptr", "double", "ptr"], Flag::NOUNWIND),
    rt("ts_map_clear", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_size", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_keys", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_map_values", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_new", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_rest", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_iter_next_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_adopt", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_argv", "ptr", &[], Flag::NOUNWIND),
    rt("ts_env", "ptr", &[], Flag::NOUNWIND),
    rt("ts_exit", "void", &["double"], f(Flag::NORETURN, Flag::NOUNWIND)),
    rt("ts_cwd", "ptr", &[], Flag::NOUNWIND),
    rt("ts_read_file", "ptr", &["ptr"], Flag::NONE),
    rt("ts_write_file", "void", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_exists", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_readdir", "ptr", &["ptr"], Flag::NONE),
    rt("ts_mkdir", "void", &["ptr", "i32"], Flag::NONE),
    rt("ts_unlink", "void", &["ptr"], Flag::NONE),
    rt("ts_path_join", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_basename", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_dirname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_extname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_platform", "ptr", &[], Flag::NOUNWIND),
    rt("ts_err_begin", "void", &[], Flag::NOUNWIND),
    rt("ts_err_end", "void", &[], Flag::NOUNWIND),
    rt("ts_init_argv", "void", &["i32", "ptr"], Flag::NOUNWIND),
    rt("ts_closure_new", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_promise_new", "ptr", &[], Flag::NOUNWIND),
    rt("ts_promise_resolve", "void", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_promise_resolved", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_promise_all", "ptr", &["ptr"], Flag::NONE),
    rt("ts_spawn", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_await", "i64", &["ptr"], Flag::NONE),
    rt("ts_task_resolve", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_run_loop", "void", &[], Flag::NONE),
    rt("ts_timer", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_set_timeout", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_resolve_f64", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_resolve_ptr", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_resolve_void", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_log_begin", "void", &[], Flag::NOUNWIND),
    rt("ts_log_end", "void", &[], Flag::NOUNWIND),
    rt("ts_log_str", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_log_num", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_int", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_log_bool", "void", &["i32"], Flag::NOUNWIND),
];

pub fn find(name: &str) -> Option<&'static Rt> {
    RUNTIME.iter().find(|r| r.name == name)
}

/// The `declare` lines for the helpers a module actually calls. Emitting all
/// ninety-seven would be harmless but makes the IR unreadable when something
/// has to be inspected by hand.
pub fn declarations(used: &BTreeSet<&'static str>) -> String {
    let mut out = String::new();
    for name in used {
        let Some(r) = find(name) else { continue };
        let mut attrs = String::new();
        if r.flags.has(Flag::NOUNWIND) {
            attrs.push_str(" nounwind");
        }
        if r.flags.has(Flag::NORETURN) {
            attrs.push_str(" noreturn");
        }
        if r.flags.has(Flag::RETURNS_TWICE) {
            attrs.push_str(" returns_twice");
        }
        if r.flags.has(Flag::COLD) {
            attrs.push_str(" cold");
        }
        out.push_str(&format!(
            "declare {} @{}({}){}\n",
            r.ret,
            r.name,
            r.params.join(", "),
            attrs
        ));
    }
    out
}
