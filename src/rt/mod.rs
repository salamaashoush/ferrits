//! The runtime's C surface, as the compiler sees it.
//!
//! One table so the MIR builder, the emitter and the `declare` lines cannot
//! disagree about a signature. Getting one wrong produces IR that verifies and
//! then miscompiles, which is the reason this is a table and not a hundred
//! format strings.

#![allow(dead_code)]

use std::fmt::Write as _;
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
    /// The helper builds an `unknown`, so the module has to hand the runtime
    /// that type's encoding before anything runs: the two boolean singletons,
    /// the tags `ty::sum_slots` computed and the element operations the
    /// emitter wrote for it. None of the three is something the runtime could
    /// write down, and a program that reaches none of these helpers pays for
    /// none of it, which is what keeps a hello world from linking the
    /// collections.
    pub const UNKNOWN: Flag = Flag(64);
    /// The helper registers a TypeScript closure that sqlite will call, so the
    /// module has to hand the runtime the cell encoding first: the tags
    /// `ty::sum_slots` gave the five shapes a column value has, and the
    /// element operations for one. It is `UNKNOWN`'s problem under another
    /// name, and for the same reason: sqlite calls the closure, so a value has
    /// to be built where there is no emitted code to build one.
    pub const SQLCELL: Flag = Flag(128);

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
        Ty::Num | Ty::NumSet(_) => {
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

/// What one slot of a container's payload is, for the reader that cannot know
/// it statically: an `unknown` holding an array or a record.
///
/// The tag on such a value says only that it is an array, so the array has to
/// say what its slots mean before one can be read out. These are the numbers
/// `TSI_ANY_*` in `runtime/rt.h` and nothing may reorder them; `abi-check`
/// holds the two lists together.
///
/// Zero is what a payload nobody described answers, and a container whose
/// elements answer it is refused where a program widens it into an `unknown`,
/// rather than letting a read of one guess.
pub fn any_kind(t: &crate::ty::Ty, int_repr: bool) -> i32 {
    use crate::ty::Ty;
    match t {
        // A value that may be absent is a pointer either side: the null
        // pointer is `undefined` and the singleton is `null`, and both have
        // the tag zero the encoding gives them. An optional number is a spare
        // NaN instead, which no tag can be read out of.
        Ty::Opt(inner, _) if inner.is_ptr() => any_kind(inner, int_repr),
        Ty::Unknown => 1,
        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 2,
        Ty::Num | Ty::NumSet(_) => {
            if int_repr {
                4
            } else {
                3
            }
        }
        Ty::Bool => 5,
        Ty::Array(_) => 6,
        Ty::Dict(_) => 7,
        _ => 0,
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

mod array;
mod arraybuffer;
mod assert;
mod bigint;
mod blob;
mod buffer;
mod atomics;
mod bytes;
mod child;
mod clone;
mod collection;
mod console;
mod core;
mod crypto;
mod date;
mod dgram;
mod diagnostics;
mod dns;
mod event;
mod ffi;
mod fs;
mod gfx;
mod http;
mod http2;
mod httpc;
mod intl;
mod iter;
mod json;
mod regex;
mod math;
mod napi;
mod net;
mod nodestream;
mod os;
mod parallel;
mod path;
mod process;
mod promise;
mod pty;
mod querystring;
mod readline;
mod stream;
mod string;
mod pg;
mod sqlite;
mod subtle;
mod text;
mod tls;
mod tui;
mod url;
mod wasm;
mod sse;
mod worker;
mod ws;
mod zlib;

/// One table per surface, so a helper's signature sits beside the members
/// that call it rather than in a list of four hundred.
static TABLES: &[&[Rt]] = &[
    array::MEMBERS,
    arraybuffer::MEMBERS,
    assert::MEMBERS,
    bigint::MEMBERS,
    blob::MEMBERS,
    buffer::MEMBERS,
    atomics::MEMBERS,
    bytes::MEMBERS,
    child::MEMBERS,
    clone::MEMBERS,
    collection::MEMBERS,
    console::MEMBERS,
    core::MEMBERS,
    crypto::MEMBERS,
    date::MEMBERS,
    dgram::MEMBERS,
    diagnostics::MEMBERS,
    dns::MEMBERS,
    event::MEMBERS,
    ffi::MEMBERS,
    fs::MEMBERS,
    http::MEMBERS,
    http2::MEMBERS,
    httpc::MEMBERS,
    intl::MEMBERS,
    iter::MEMBERS,
    json::MEMBERS,
    regex::MEMBERS,
    math::MEMBERS,
    napi::MEMBERS,
    net::MEMBERS,
    nodestream::MEMBERS,
    os::MEMBERS,
    parallel::MEMBERS,
    path::MEMBERS,
    process::MEMBERS,
    promise::MEMBERS,
    pty::MEMBERS,
    querystring::MEMBERS,
    readline::MEMBERS,
    stream::MEMBERS,
    string::MEMBERS,
    pg::MEMBERS,
    sqlite::MEMBERS,
    subtle::MEMBERS,
    text::MEMBERS,
    tls::MEMBERS,
    gfx::core::MEMBERS,
    gfx::shapes::MEMBERS,
    gfx::textures::MEMBERS,
    gfx::text::MEMBERS,
    gfx::models::MEMBERS,
    gfx::audio::MEMBERS,
    gfx::gl::MEMBERS,
    gfx::gui::MEMBERS,
    tui::MEMBERS,
    url::MEMBERS,
    wasm::MEMBERS,
    sse::MEMBERS,
    worker::MEMBERS,
    ws::MEMBERS,
    zlib::MEMBERS,
];

pub fn all() -> impl Iterator<Item = &'static Rt> {
    TABLES.iter().flat_map(|t| t.iter())
}

pub fn count() -> usize {
    all().count()
}

/// What the C tests in `runtime/tests` link against and the compiler does not
/// call. It is not compiler surface, so it does not belong in the table, and
/// it cannot be `static`.
const TEST_ONLY: &[&str] = &["ts_stats_live"];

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

    for r in all() {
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
const LOOP_UNITS: &[&str] =
    &["async.c", "dgram.c", "dns.c", "fs.c", "http.c", "httpc.c", "napi_async.c", "net.c", "stream.c", "subtle.c", "tls.c", "worker.c", "zlib.c", "http2.c"];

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
    ("TsBuffer", "TsBuffer"),
    ("TsWasmMemory", "TsWasmMemory"),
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

/// The helpers whose only failure is a raise they perform as their last act,
/// and the twin that reports it instead.
///
/// A raise crossing a C frame has to go through the unwinder, which for
/// `await` of a rejected promise is `_Unwind_RaiseException` and the
/// `_Unwind_Find_FDE` search under it: 40% of the call, searching for a
/// handler the compiler already found. The twin sets `tsi_exc` and
/// `tsi_exc_ops`, which is where the raise would have left them, and writes a
/// flag through its last argument for the caller to branch on.
///
/// A row here is a promise about the helper: it has to leave the frame in the
/// same state either way, and the raising half has to be written in terms of
/// the checked one so the two cannot come to disagree.
pub static CHECKED: &[(&str, &str)] = &[("ts_await_value", "ts_await_value_or")];

/// The twin, where a helper has one.
pub fn checked_twin(name: &str) -> Option<&'static str> {
    CHECKED.iter().find(|(raising, _)| *raising == name).map(|(_, checked)| *checked)
}

pub fn find(name: &str) -> Option<&'static Rt> {
    static IDX: std::sync::OnceLock<rustc_hash::FxHashMap<&'static str, &'static Rt>> =
        std::sync::OnceLock::new();
    IDX.get_or_init(|| all().map(|r| (r.name, r)).collect()).get(name).copied()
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
        let _ = writeln!(
            out,
            "declare {} @{}({}){}",
            r.ret,
            r.name,
            r.params.join(", "),
            attrs
        );
    }
    out
}
