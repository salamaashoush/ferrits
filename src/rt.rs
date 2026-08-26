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
    /// Provided by libc rather than by `runtime.c`, so the ABI check has
    /// nothing of ours to compare it against.
    pub const LIBC: Flag = Flag(16);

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
    rt("_setjmp", "i32", &["ptr"], f(Flag::RETURNS_TWICE, Flag::LIBC)),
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
