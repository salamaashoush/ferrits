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
    /// Provided by libc rather than by the runtime, so the ABI check has
    /// nothing of ours to compare it against.
    pub const LIBC: Flag = Flag(16);
    /// The helper can leave work on the event loop: a timer, a descriptor the
    /// poller watches, a job handed to the thread pool, a promise nothing has
    /// settled. A program that calls none of these has nothing to drain when
    /// its last statement finishes, and `emit.rs` leaves `ts_run_loop` out,
    /// which is what lets the linker drop the loop and everything it roots.
    ///
    /// `abi-check` holds this against the runtime: a helper defined in one of
    /// the units that own the loop must carry it, and one defined elsewhere
    /// must not. Getting it wrong the permissive way is a program that exits
    /// before its callback runs, so the two halves are compared rather than
    /// trusted.
    pub const LOOP: Flag = Flag(32);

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
const fn f4(a: Flag, b: Flag, c: Flag, d: Flag) -> Flag {
    Flag(a.0 | b.0 | c.0 | d.0)
}

/// How a runtime helper that works on any element should read one.
///
/// A helper such as `ts_array_join` is handed the payload and this, because
/// the payload is uniform bytes and the compiler is the only side that knows
/// what they mean.
pub fn elem_kind(t: &crate::ty::Ty, int_repr: bool) -> i32 {
    use crate::ty::Ty;
    match t {
        Ty::Num => {
            if int_repr {
                4
            } else {
                0
            }
        }
        Ty::Str => 1,
        Ty::Bool => 3,
        _ => 2,
    }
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
    // The pieces of a template literal or an `a + b + c` chain, as a stack
    // array the emitter fills. One call where folding pairwise was k-1.
    rt("ts_str_concat_n", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    // `acc = acc + x`, where the first piece is the target being written.
    rt("ts_str_append_n", "ptr", &["ptr", "i64"], Flag::NONE),
    rt("ts_str_eq", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_num_to_str", "ptr", &["double"], Flag::NOUNWIND),
    // Throws a RangeError for a radix outside 2..36, exactly as node does, so
    // it is the one string helper that unwinds.
    rt("ts_num_to_radix", "ptr", &["double", "double"], Flag::NONE),
    rt("ts_num_to_exponential", "ptr", &["double", "double", "i32"], Flag::NONE),
    rt("ts_num_to_precision", "ptr", &["double", "double", "i32"], Flag::NONE),
    // `Math`, from the fdlibm V8 ships rather than from the machine's `libm`,
    // which disagrees with node on a quarter of the values tried. See
    // `runtime/math.cpp` and `runtime/vendor/NOTICE`.
    rt("ts_math_acos", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_acosh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_asin", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_asinh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_atan", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_atan2", "double", &["double", "double"], Flag::NOUNWIND),
    rt("ts_math_atanh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_cbrt", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_cos", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_cosh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_exp", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_expm1", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log1p", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log2", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_log10", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_sin", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_sinh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_tan", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_tanh", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_fround", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_f16round", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_clz32", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_hypot2", "double", &["double", "double"], Flag::NOUNWIND),
    rt("ts_math_hypot3", "double", &["double", "double", "double"], Flag::NOUNWIND),
    rt("ts_math_hypot", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_math_sum_precise", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_math_round", "double", &["double"], Flag::NOUNWIND),
    rt("ts_math_random", "double", &[], Flag::NOUNWIND),
    // `undefined` outside the string, so it answers a boxed double or null
    // rather than a number.
    rt("ts_str_code_point_at", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_int_to_str", "ptr", &["i64"], Flag::NOUNWIND),
    rt("ts_bool_to_str", "ptr", &["i32"], Flag::NOUNWIND),
    // The two `String` statics that build a string out of numbers. Both take
    // any number of arguments, so both take the array the call site builds.
    rt("ts_str_from_char_code", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_from_code_point", "ptr", &["ptr"], Flag::NONE),
    rt("ts_str_is_well_formed", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_str_to_well_formed", "ptr", &["ptr"], Flag::NOUNWIND),
    // `util`'s two string helpers. `styleText` throws on a format name it does
    // not have, which is the one thing about it that can fail.
    rt("ts_strip_vt", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_style_text", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_array_new", "ptr", &["i64", "i64", "ptr"], Flag::NOUNWIND),
    rt("ts_array_ensure", "ptr", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_array_push_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_oob", "void", &["i64", "i64"], f3(Flag::NORETURN, Flag::COLD, Flag::NOUNWIND)),
    rt("ts_now_ms", "i64", &[], Flag::NOUNWIND),
    // `Date`. One helper answers every getter, taking which field it is and
    // whether the question was asked in UTC, so sixteen members are sixteen
    // lines in `src/api/date.rs` and one function in the runtime.
    //
    // Only `toISOString` can throw, an instant that is not a date being a
    // `RangeError` rather than a string.
    rt("ts_date_new", "ptr", &["double"], Flag::NOUNWIND),
    rt("ts_date_now", "ptr", &[], Flag::NOUNWIND),
    rt("ts_date_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_time", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_date_field", "double", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_date_tz_offset", "double", &["ptr"], Flag::NOUNWIND),
    rt(
        "ts_date_utc",
        "double",
        &["double", "double", "double", "double", "double", "double", "double"],
        Flag::NOUNWIND,
    ),
    rt(
        "ts_date_local",
        "double",
        &["double", "double", "double", "double", "double", "double", "double"],
        Flag::NOUNWIND,
    ),
    rt("ts_date_iso", "ptr", &["ptr"], Flag::NONE),
    rt("ts_current_exc", "ptr", &[], Flag::NOUNWIND),
    // `String(e)`, which for an error is its name and its message. It reads
    // the message through the offset `ts_set_error_layout` installed, so it
    // works for a subclass without knowing the layout.
    rt("ts_error_to_str", "ptr", &["ptr"], Flag::NOUNWIND),
    // It raises, so it is the one helper that must not be `nounwind`: LLVM
    // deletes the unwind edge of an `invoke` whose callee cannot unwind, and
    // deleting this one takes every cleanup pad in the program with it.
    rt("ts_throw", "void", &["ptr", "ptr"], Flag::NORETURN),
    rt("ts_exc_release", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_task_reject_current", "void", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // Driving a generator runs the program's own code, so it throws whatever
    // that body throws.
    rt("ts_gen_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_next", "i32", &["ptr"], Flag::LOOP),
    rt("ts_gen_value", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_yield", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_gen_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // An async generator steps by entering its body, which is the program's
    // own code and throws whatever that throws. `ts_agen_drop` runs the
    // frame's release, which is the compiler's code for the same reason.
    rt("ts_agen_new", "ptr", &["ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_step", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_agen_step_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_yield", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_agen_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_str_slice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_substring", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_substr", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_at", "ptr", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_index_of", "double", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_last_index_of", "double", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_starts_with", "i32", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_ends_with", "i32", &["ptr", "ptr", "double", "i32"], Flag::NOUNWIND),
    rt("ts_str_includes", "i32", &["ptr", "ptr", "double"], Flag::NOUNWIND),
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
    rt("ts_str_split", "ptr", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_str_new_lit", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_num_to_fixed", "ptr", &["double", "double"], Flag::NOUNWIND),
    rt("ts_array_join", "ptr", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_array_slice", "ptr", &["ptr", "double", "double", "i32"], Flag::NOUNWIND),
    rt("ts_array_concat", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_array_reverse", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_pop_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_shift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_array_unshift_slot", "ptr", &["ptr"], Flag::NOUNWIND),
    // It calls the program's own comparator, so it throws whatever that
    // throws. Claiming otherwise cost the `try` around a `sort` its landing
    // pad, and the throw walked out of the process instead.
    rt("ts_array_sort", "void", &["ptr", "ptr", "i32"], Flag::NONE),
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
    // How the program lays out an `Error`: the message's byte offset, the
    // object's size, its vtable if it is polymorphic, and its counting
    // operations. Extending `Error` puts a vtable pointer in front of the
    // message, so neither the offset nor the size is a constant the runtime
    // can know. A size of zero means the program has no `Error` of the
    // expected shape.
    rt("ts_set_error_layout", "void", &["i64", "i64", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_closure_new", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // Typed arrays. Every one is a memset, a memcpy or a memchr, and none of
    // them throws: an index outside the array is clamped rather than refused,
    // which is what `Array.prototype.slice` does and what node does here.
    rt("ts_bytes_fill", "ptr", &["ptr", "double", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_set", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_bytes_slice", "ptr", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_index_of", "i64", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_bytes_includes", "i32", &["ptr", "double", "double"], Flag::NOUNWIND),
    rt("ts_promise_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // `node:fs/promises`. Each hands its syscall to the threadpool and answers
    // a pending promise, and each rejects rather than throwing, so nothing
    // unwinds out of one. The message a rejection carries is node's, which is
    // libuv's error table rather than `strerror`'s.
    rt("ts_read_file_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_write_file_async", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_unlink_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_rmdir_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_mkdir_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_access_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_rename_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_copy_file_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readdir_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_rm_async", "ptr", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_cp_async", "ptr", &["ptr", "ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stat_async", "ptr", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_open_async", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_chmod_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_chown_async", "ptr", &["ptr", "double", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_link_async", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_readlink_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_realpath_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_truncate_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_utimes_async", "ptr", &["ptr", "double", "double", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_mkdtemp_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // What `stat` answers: fourteen numbers behind one accessor, and the mode
    // tests behind another. The index and the `S_IFMT` value are constants the
    // table passes, which is why neither needs a helper per field.
    rt("ts_stats_field", "double", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stats_mode_is", "i32", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stats_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stats_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // What `open` answers. The drop closes the descriptor if `close` did not.
    rt("ts_fh_fd", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_read_file", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_write_file", "ptr", &["ptr", "ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_stat", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_truncate", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_chmod", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_chown", "ptr", &["ptr", "double", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_utimes", "ptr", &["ptr", "double", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_fh_sync", "ptr", &["ptr", "i32"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Sockets. A `Listener` and a `Socket` are one counted object under two
    // types, so there is one counting pair and the accessors are shared where
    // the question is the same one asked of either end.
    rt("ts_set_null", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_watch_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_fd", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_peer_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_watch_peer_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The name lookup goes to the pool and everything after it is a
    // non-blocking syscall on the loop thread, so none of these can throw:
    // a failure is a rejected promise like any other.
    rt("ts_listen_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_connect_async", "ptr", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_accept_async", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_read", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_write", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_shutdown", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_socket_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The HTTP server. The handler is called from the runtime, so `ts_serve`
    // is where an exception from one would surface; everything else here is a
    // read or a settle and none of it throws.
    rt("ts_serve", "ptr", &["ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_http_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_port", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_address", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_done", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_http_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `Request` and a `Response` are one object under two types, so one
    // counting pair and one set of accessors serves both halves.
    rt("ts_msg_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_method", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_url", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_status", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Both halves of a body, and each answers a promise because that is what
    // the specification says it answers. A body is buffered by the time a
    // handler runs, so both settle before they are handed over.
    rt("ts_msg_text", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_bytes", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_body_used", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_body_stream", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_msg_headers", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new_bytes", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_response_new_stream", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The one member of a `Response` init that is not a header. It throws,
    // because a status outside the range is a `RangeError` rather than a
    // response nobody can read.
    rt("ts_msg_set_status", "void", &["ptr", "double"], Flag::LOOP),
    rt("ts_headers_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `ReadableStream`. `read` and `read_done` are the pair `for await`
    // lowers to, written for an async generator and reused unchanged; `lock`
    // is the only one that throws, because a second reader is a `TypeError`
    // rather than a value.
    rt("ts_stream_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_read", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_stream_read_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_cancel", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_locked", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_stream_lock", "void", &["ptr"], Flag::LOOP),
    rt("ts_stream_unlock", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The reader, which holds the lock. `get_reader` is the only one that
    // throws: a stream already locked is a `TypeError` rather than a value.
    rt("ts_stream_get_reader", "ptr", &["ptr"], Flag::LOOP),
    // A stream the program produces, and the controller it fills it through.
    // `new_from` and `read` both call back into compiled code, so neither can
    // claim not to unwind: a `pull` that throws passes through them.
    rt("ts_stream_new_from", "ptr", &["ptr", "ptr", "ptr", "double", "ptr"], Flag::LOOP),
    // Enqueueing into a stream that is closed and closing one twice are both
    // `TypeError`s the standard names, so neither can claim not to unwind.
    rt("ts_controller_enqueue", "void", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_controller_close", "void", &["ptr"], Flag::LOOP),
    rt("ts_controller_error", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_controller_desired", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_read", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_read_done", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_release", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_cancel", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reader_closed", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `tee`, which is the one member of the readable side that needs no type
    // of its own: two branches over one source, handed back in an array of two
    // because a tuple is a layout the compiler lays out and the runtime does
    // not know. Locking the source is what makes it throw.
    rt("ts_stream_tee", "ptr", &["ptr"], Flag::LOOP),
    // Both ends of a pipe are locked, so both of these throw for a stream
    // somebody else is already reading or writing.
    rt("ts_stream_pipe_to", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_stream_pipe_through", "ptr", &["ptr", "ptr"], Flag::LOOP),
    // The writable side. `new_from` calls a `start` the program wrote and the
    // two locking helpers refuse a stream a writer already holds, so those are
    // the three that unwind.
    rt("ts_writable_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_new_from", "ptr", &["ptr", "ptr", "ptr", "ptr", "double", "ptr"], Flag::LOOP),
    rt("ts_writable_locked", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_lock", "void", &["ptr"], Flag::LOOP),
    rt("ts_writable_unlock", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_close", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_abort", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writable_get_writer", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_wcontroller_error", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A write calls the sink, which is code the program wrote, so it unwinds.
    rt("ts_writer_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_write", "ptr", &["ptr", "ptr"], Flag::LOOP),
    rt("ts_writer_close", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_writer_abort", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_writer_release", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_desired", "double", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_ready", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_writer_closed", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // The transform, which is one of each back to back. The two accessors hand
    // back the halves it holds; the encoding streams are the same object with
    // a decoder in place of the program's own transformer.
    rt("ts_transform_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_new_from", "ptr", &["ptr", "ptr", "ptr", "double", "ptr", "ptr"], Flag::LOOP),
    rt("ts_transform_readable", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_writable", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_encoding", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_fatal", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_transform_ignore_bom", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Only the label can be wrong, and it is wrong in exactly the way
    // `new TextDecoder` is wrong.
    rt("ts_decoder_stream_new", "ptr", &["ptr", "i32", "i32"], Flag::LOOP),
    rt("ts_encoder_stream_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    // `URL` and `URLSearchParams`, over the parser node ships. Only the
    // constructor throws, and only for input the standard says is not a URL.
    rt("ts_url_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_new", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_url_can_parse", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_parse", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_href", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_protocol", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_username", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_password", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_host", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_hostname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_port", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_pathname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_search", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_hash", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_origin", "ptr", &["ptr"], Flag::NOUNWIND),
    // A component the standard says cannot hold what it was given is left as
    // it was rather than refused, which is what both engines do.
    rt("ts_url_set_href", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_protocol", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_username", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_password", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_host", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_hostname", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_port", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_pathname", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_search", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_hash", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_search_params", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_new", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_append", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_set", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // `delete` and `has` each have a one-argument and a two-argument form, and
    // which one a call is cannot be read off the values: `delete(k, "")` is
    // not `delete(k)`. The count goes over as its own argument.
    rt("ts_params_delete", "void", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_params_has", "i32", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_params_get", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_get_all", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_sort", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_size", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_to_string", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_keys", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_values", "ptr", &["ptr"], Flag::NOUNWIND),
    // `JSON.stringify`, as a writer the compiler drives. Nothing here walks a
    // value: the layout is the compiler's and what these do is append bytes,
    // which is why there is no `ts_json_stringify(value)` to be found.
    rt("ts_json_begin", "ptr", &["double", "ptr"], Flag::NOUNWIND),
    rt("ts_json_str", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_num", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_json_bool", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_json_null", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_key", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // The compact form: the name arrives with its punctuation attached, so
    // the writer decides no separator at all.
    rt("ts_json_lit_num", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_json_lit_bool", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_json_lit_str", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_lit_key", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // A name and its value together, which is what a layout's field is and
    // what two calls made into two of everything.
    rt("ts_json_field_num", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    rt("ts_json_field_bool", "void", &["ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_json_field_str", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_index", "void", &["ptr", "double"], Flag::NOUNWIND),
    // A whole array of scalars in one call, which is what knowing the element
    // type buys: the open, every element and the close together.
    rt("ts_json_arr_f64", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_i64", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_str", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_json_obj_open", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_obj_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_open", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_arr_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_json_end", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_headers_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_get", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_set", "void", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_has", "i32", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_headers_delete", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `TextDecoder` and `TextEncoder`. Only the constructor throws, and only
    // for a label the Encoding Standard does not have or this does not decode.
    rt("ts_decoder_new", "ptr", &["ptr", "i32", "i32"], Flag::NONE),
    rt("ts_encoder_new", "ptr", &[], Flag::NOUNWIND),
    rt("ts_coder_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_encoding", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_fatal", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_ignore_bom", "i32", &["ptr"], Flag::NOUNWIND),
    // A `fatal` decoder throws a TypeError on malformed input, so this is not
    // nounwind either.
    rt("ts_decoder_decode", "ptr", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_encode_utf8", "ptr", &["ptr"], Flag::NOUNWIND),
    // The URI escapes and the two base64 functions. The `i32` on each pair is
    // which of the two members it is: `encodeURIComponent` escapes the
    // reserved characters and `encodeURI` does not, and `decodeURI` refuses to
    // decode exactly what `encodeURI` refused to escape.
    //
    // Only the encoder cannot throw. Every decoder here can: a malformed
    // escape is a `URIError` and a string that is not base64 is an
    // `InvalidCharacterError`, and both arrive from outside the program.
    rt("ts_uri_encode", "ptr", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_uri_decode", "ptr", &["ptr", "i32"], Flag::NONE),
    rt("ts_base64_encode", "ptr", &["ptr"], Flag::NONE),
    rt("ts_base64_decode", "ptr", &["ptr"], Flag::NONE),
    // The value a promise settles with is the promise's until it is dropped,
    // so it is given the counting operations for that value up front, where
    // the type is known.
    rt("ts_promise_new_of", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_resolve", "void", &["ptr", "i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_resolved", "ptr", &["i64", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_all", "ptr", &["ptr"], Flag::LOOP),
    // `Promise.allSettled` builds an object per outcome, and only the compiler
    // knows those layouts, so the loop is emitted rather than called. These
    // are the three things it needs from the runtime: wait without throwing,
    // then take the value or the error, each with a reference already taken.
    rt("ts_promise_resolved_obj", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_resolved_owned", "ptr", &["i64", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // A `then` reaction never runs in the turn that registered it, so the
    // task it becomes is queued rather than entered.
    rt("ts_spawn_reaction", "ptr", &["ptr", "ptr", "ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_any_wait", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_await_settled", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_take_value", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_take_error", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_rejected", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_race", "ptr", &["ptr", "ptr"], Flag::LOOP),
    // The body runs synchronously up to its first `await`, so spawning enters
    // it and anything it throws comes back out here.
    rt("ts_spawn", "ptr", &["ptr", "ptr", "ptr", "ptr"], Flag::LOOP),
    rt("ts_await", "i64", &["ptr"], Flag::LOOP),
    rt("ts_promise_settled", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Whether an `await` may take its value without yielding, which only a
    // `then` reaction may: it was parked on this promise before its body ran.
    rt("ts_await_ready", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_promise_closure", "ptr", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_task_park", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_await_value", "i64", &["ptr"], Flag::LOOP),
    // Cancellation. `ts_signal_check` raises where the signal has already
    // aborted, and so does `ts_await_value` for a task the signal cancelled,
    // which is why that one has never been `nounwind`.
    rt("ts_signal_new", "ptr", &[], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_aborted", "i32", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_reason", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_abort", "void", &["ptr", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_signal_check", "void", &["ptr"], Flag::LOOP),
    rt("ts_set_cancel_layout", "void", &["i64", "i64", "ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // Structured concurrency. `collect` and `join` raise the first child
    // failure; `drop` cancels and waits, and the releases it runs are the
    // compiler's own code, which cannot raise.
    rt("ts_group_new", "ptr", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_dup", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_drop", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_spawning", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_add", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_collect", "ptr", &["ptr"], Flag::LOOP),
    rt("ts_group_join", "void", &["ptr"], Flag::LOOP),
    rt("ts_group_abandon", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_group_size", "i64", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_task_resolve", "void", &["i64"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_run_loop", "void", &[], Flag::LOOP),
    rt("ts_timer", "ptr", &["double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_set_timeout", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_resolve_f64", "void", &["ptr", "double"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_resolve_ptr", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_reject_error", "void", &["ptr", "ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    rt("ts_resolve_void", "void", &["ptr"], f(Flag::NOUNWIND, Flag::LOOP)),
    // `util.inspect`, as a stack of frames the compiler drives. The walk is
    // emitted from the static type and the widths are measured here, which is
    // the split `runtime/inspect.c` opens with.
    rt("ts_ins_begin", "void", &["i32"], Flag::NOUNWIND),
    rt("ts_ins_base", "void", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_ins_more", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_ins_key", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_arrow", "void", &[], Flag::NOUNWIND),
    rt("ts_ins_str", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_word", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_ins_num", "void", &["double"], Flag::NOUNWIND),
    rt("ts_ins_int", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_ins_bool", "void", &["i32"], Flag::NOUNWIND),
    rt("ts_ins_end", "void", &[], Flag::NOUNWIND),
    rt("ts_ins_take", "ptr", &[], Flag::NOUNWIND),
    // `console.table` inspects each cell with no line-break budget, which is
    // node's `breakLength: Infinity` for that call.
    rt("ts_ins_flat", "void", &["i32"], Flag::NOUNWIND),
    // The table itself: the compiler names the columns, having the shape of
    // the rows, and this measures and draws.
    rt("ts_table_begin", "void", &[], Flag::NOUNWIND),
    rt("ts_table_col", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_table_row", "void", &[], Flag::NOUNWIND),
    rt("ts_table_index", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_table_cell", "void", &["ptr"], Flag::NOUNWIND),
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
    rt("ts_stdio_write_bytes", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_stdio_fd", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_is_tty", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_columns", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_stdio_rows", "ptr", &["ptr"], Flag::NOUNWIND),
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
    rt("ts_fmt_end", "ptr", &[], Flag::NOUNWIND),
    rt("ts_log_raw", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_log_raw_num", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_raw_int", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_raw_i64", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_log_raw_bool", "void", &["i32"], Flag::NOUNWIND),
    rt("ts_log_begin", "void", &[], Flag::NOUNWIND),
    rt("ts_log_end", "void", &[], Flag::NOUNWIND),
    rt("ts_log_str", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_log_num", "void", &["double"], Flag::NOUNWIND),
    rt("ts_log_int", "void", &["i64"], Flag::NOUNWIND),
    rt("ts_log_bool", "void", &["i32"], Flag::NOUNWIND),
];

/// The two the C tests in `runtime/tests` link against. Neither is compiler
/// surface, so neither belongs in the table, and neither can be `static`.
const TEST_ONLY: &[&str] = &["ts_stats_live", "ts_str_flatten"];

/// Checks this table against what the runtime actually compiles to.
///
/// The table is where the emitter's `declare` lines and the builder's call
/// types both come from; the C is what runs. An arity or a slot that disagrees
/// produces IR that verifies and then miscompiles, and until this existed
/// nothing looked at both halves. Comparing against compiled IR rather than
/// against a C header is deliberate: a header would be a third description of
/// the same ABI, and three descriptions drift faster than two.
pub fn check_abi(ir: &str) -> Vec<String> {
    let mut problems = Vec::new();
    let mut defined: BTreeSet<String> = BTreeSet::new();

    for line in ir.lines() {
        let Some(rest) = line.strip_prefix("define ") else { continue };
        let Some(at) = rest.find(" @") else { continue };
        let head = &rest[..at];
        // A `static` function is not surface, whatever it is called.
        if head.split_whitespace().any(|t| t == "internal") {
            continue;
        }
        let Some(ret) = head.split_whitespace().next_back() else { continue };
        let after = &rest[at + 2..];
        let Some(open) = after.find('(') else { continue };
        let name = &after[..open];
        if !name.starts_with("ts_") {
            continue;
        }
        let Some(close) = matching_paren(after, open) else { continue };
        let params: Vec<&str> = after[open + 1..close]
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(|p| p.split_whitespace().next().unwrap_or(""))
            .collect();

        defined.insert(name.to_string());
        let Some(want) = find(name) else {
            if !TEST_ONLY.contains(&name) {
                problems.push(format!(
                    "{name} is exported by the runtime but not in the table; declare it or make it `static`"
                ));
            }
            continue;
        };
        if want.ret != ret {
            problems.push(format!("{name} returns {ret}, and the table says {}", want.ret));
        }
        if want.params != params.as_slice() {
            problems.push(format!(
                "{name} takes ({}), and the table says ({})",
                params.join(", "),
                want.params.join(", ")
            ));
        }
    }

    for r in RUNTIME {
        if !r.flags.has(Flag::LIBC) && !defined.contains(r.name) {
            problems.push(format!("{} is in the table but the runtime does not define it", r.name));
        }
    }
    problems
}

/// The runtime units that own the event loop.
///
/// A helper defined in one of these can leave work behind: a timer, a
/// descriptor the poller watches, a job on the thread pool, a promise nothing
/// has settled. `poll.c` and `pool.c` are the loop itself and export nothing
/// under `ts_`, which is why they are not here.
///
/// `sys.c` is not either, though it reads files: its `readFileSync` and the
/// rest are blocking syscalls that return before they answer, which is a
/// different thing from work the loop has to come back to.
const LOOP_UNITS: &[&str] = &["async.c", "fs.c", "http.c", "net.c", "stream.c"];

/// Whether every helper's `LOOP` flag agrees with the unit that defines it.
///
/// The flag is what lets `emit.rs` leave `ts_run_loop` out of a program that
/// cannot need it, and being wrong the permissive way is a program that exits
/// before its callback runs. So the two halves are compared rather than
/// trusted: `unit` is the file, `defined` the `ts_` names its IR exported.
pub fn check_loop_flags(units: &[(String, Vec<String>)]) -> Vec<String> {
    let mut problems = Vec::new();
    for (unit, defined) in units {
        let owns = LOOP_UNITS.contains(&unit.as_str());
        for name in defined {
            let Some(r) = find(name) else { continue };
            let marked = r.flags.has(Flag::LOOP);
            if owns && !marked {
                problems.push(format!(
                    "{name} is defined in {unit}, which owns the loop, and the table does not mark it LOOP"
                ));
            } else if !owns && marked {
                problems.push(format!(
                    "{name} is defined in {unit}, which does not own the loop, and the table marks it LOOP"
                ));
            }
        }
    }
    problems
}

/// Every `ts_` function an LLVM module defines, for the check above.
pub fn defined_in(ir: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in ir.lines() {
        let Some(rest) = line.strip_prefix("define ") else { continue };
        let Some(at) = rest.find(" @") else { continue };
        if rest[..at].split_whitespace().any(|t| t == "internal") {
            continue;
        }
        let after = &rest[at + 2..];
        let Some(open) = after.find('(') else { continue };
        let name = &after[..open];
        if name.starts_with("ts_") {
            out.push(name.to_string());
        }
    }
    out
}

/// The layouts the emitter writes into every module and the runtime declares
/// in C. Both describe the same bytes and neither reads the other, so a field
/// added on one side and not the other is silent memory corruption rather than
/// a build failure. The pairs differ in name where the two halves call the
/// same bytes different things.
const SHARED_LAYOUTS: &[(&str, &str)] = &[
    ("TsString", "TsString"),
    ("TsArray", "TsArray"),
    ("TsElemOps", "TsElemOps"),
    ("TsClosure", "TsClosureRef"),
];

pub fn shared_layouts() -> usize {
    SHARED_LAYOUTS.len()
}

pub fn check_layouts(runtime_ir: &str, prelude: &str) -> Vec<String> {
    let mut problems = Vec::new();
    for (ll, c) in SHARED_LAYOUTS {
        let ours = layout_of(prelude, &format!("%{ll} = type "));
        let theirs = layout_of(runtime_ir, &format!("%struct.{c} = type "));
        match (ours, theirs) {
            (None, _) => problems.push(format!("the emitter no longer declares %{ll}")),
            (_, None) => problems.push(format!("the runtime no longer defines struct {c}")),
            (Some(a), Some(b)) if a != b => {
                problems.push(format!("%{ll} is {a} in the emitter and {b} in the runtime"));
            }
            _ => {}
        }
    }
    problems
}

fn layout_of(text: &str, prefix: &str) -> Option<String> {
    text.lines().find_map(|l| l.trim().strip_prefix(prefix)).map(|t| t.trim().to_string())
}

/// The index of the `)` closing the `(` at `open`.
fn matching_paren(s: &str, open: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0i32;
    for (i, c) in b.iter().enumerate().skip(open) {
        match c {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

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
