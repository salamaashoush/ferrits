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
pub struct Flag(u16);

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
    /// The helper is a lookup: it reads what it is handed, keeps none of it,
    /// answers nothing that is one of its arguments, and writes nothing a
    /// program can reach. A borrow of an element stays open across a call to
    /// one, where any other call may pop, splice or reassign the container
    /// holding it, which is `rc::mark_element_borrows`'s question and what
    /// `m.get(keys[i])` used to pay an increment and a decrement a turn for.
    pub const READONLY: Flag = Flag(1 << 8);
    /// Terminates and depends only on its arguments, with no memory effects.
    pub const PURE: Flag = Flag(1 << 9);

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
        Ty::Opt(inner, _) if inner.is_num() => 8,
        // A value that may be absent is a pointer either side: the null
        // pointer is `undefined` and the singleton is `null`, and both have
        // the tag zero the encoding gives them. An optional number is a spare
        // NaN instead, which no tag can be read out of.
        Ty::Opt(inner, _) if inner.is_ptr() => any_kind(inner, int_repr),
        Ty::Unknown | Ty::Any => 1,
        // A slot of nothing is the word an `unknown` holding `undefined` is,
        // so an array of them is read as it stands: what `Promise.all` over
        // promises of nothing answers.
        Ty::Undef | Ty::Void => 1,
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
        // An object the compiler laid out: the slot is its pointer, and what
        // says which type is the described id its operations carry beside
        // this word. One the runtime lays out has the runtime's operations,
        // which carry neither.
        Ty::Shape(_) | Ty::Class(_) | Ty::Union(_) => 9,
        // A typed array is the runtime's, and an array of them carries the
        // runtime's operations, which say an array of arrays. It is told the
        // type's where it is widened: `ty::told_where_widened`.
        Ty::TypedArray(_) => 9,
        _ => 0,
    }
}

pub struct Rt {
    pub name: &'static str,
    pub ret: &'static str,
    pub params: &'static [&'static str],
    pub flags: Flag,
    pub own: Own,
}

/// What a helper does with the references it is handed and with the one it
/// answers, which is every pass's one source for it.
///
/// A helper with no row of its own is read the way the runtime's convention
/// allows and no further: its arguments borrowed, any of them possibly kept,
/// a container possibly changed according to its type, its answer the
/// caller's. `READONLY` and `PURE` say the rest of what a lookup needs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Own {
    pub answers: Answer,
    pub keeps: Keeps,
    pub contents: Contents,
    /// The helper that makes the same value inside a region, taking the
    /// region first, where the answer is one a region may hold.
    pub region: Option<&'static str>,
}

/// What the answer is, as far as anything it points at goes. Whatever it is,
/// the caller owns a reference to it unless it is a slot.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Answer {
    Fresh,
    /// Argument `i` itself, perhaps moved by growing.
    Arg(u8),
    /// An address inside argument `i`, through which the caller loads or
    /// stores an element. Not a reference of its own.
    Slot(u8),
    /// A new container holding what argument `i` holds.
    From(u8),
}

/// Which arguments outlive the call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Keeps {
    Any,
    Nothing,
    /// These arguments, stored inside argument 0.
    Into(&'static [u8]),
}

/// What the helper may do to the containers it is handed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Contents {
    /// Whatever an argument's type allows: an array's elements may be taken,
    /// and a table handed to it may be anything.
    ByType,
    Untouched,
    /// Reads, copies or adds to an array's elements and takes none away.
    AddsElements,
    /// The same for a table's values.
    AddsValues,
    /// Writes or removes a table's values.
    WritesValues,
    /// Touches nothing itself and may run any of the program's code.
    Runs,
    /// Reorders an array's elements by calling the program's comparator.
    SortsBy,
}

impl Own {
    pub const DEFAULT: Own = Own { answers: Answer::Fresh, keeps: Keeps::Any, contents: Contents::ByType, region: None };
    pub const SLOT0: Own = Own { answers: Answer::Slot(0), keeps: Keeps::Nothing, contents: Contents::ByType, region: None };
    pub const READS: Own = Own { answers: Answer::Fresh, keeps: Keeps::Nothing, contents: Contents::ByType, region: None };
    pub const UNTOUCHED: Own = Own { answers: Answer::Fresh, keeps: Keeps::Any, contents: Contents::Untouched, region: None };
    pub const RUNS: Own = Own { answers: Answer::Fresh, keeps: Keeps::Any, contents: Contents::Runs, region: None };
    pub const ADDS_ELEMENTS: Own = Own { answers: Answer::Fresh, keeps: Keeps::Any, contents: Contents::AddsElements, region: None };
    pub const ADDS_VALUES: Own = Own { answers: Answer::Fresh, keeps: Keeps::Any, contents: Contents::AddsValues, region: None };
    pub const WRITES_VALUES: Own = Own { answers: Answer::Fresh, keeps: Keeps::Any, contents: Contents::WritesValues, region: None };

    pub const fn keeps(self, keeps: Keeps) -> Own {
        Own { keeps, ..self }
    }

    pub const fn answers(self, answers: Answer) -> Own {
        Own { answers, ..self }
    }

    pub const fn contents(self, contents: Contents) -> Own {
        Own { contents, ..self }
    }

    pub const fn in_region(self, helper: &'static str) -> Own {
        Own { region: Some(helper), ..self }
    }
}

const fn rt(
    name: &'static str,
    ret: &'static str,
    params: &'static [&'static str],
    flags: Flag,
) -> Rt {
    Rt { name, ret, params, flags, own: Own::DEFAULT }
}

/// Whether a call to this helper can throw, which decides if it needs an
/// unwind edge in the MIR.
impl Rt {
    pub fn unwinds(&self) -> bool {
        !self.flags.has(Flag::NOUNWIND) && !self.flags.has(Flag::NORETURN)
    }

    const fn own(self, own: Own) -> Rt {
        Rt { own, ..self }
    }
}

// Every helper table under this directory, written by `build.rs` from the
// listing, so a helper's signature sits beside the members that call it and
// a new file is the whole of a new surface.
include!(concat!(env!("OUT_DIR"), "/rt_registry.rs"));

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
    &["async.c", "audio.c", "audio_worklet.c", "dgram.c", "dns.c", "fs.c", "histogram.c", "http.c", "httpc.c", "napi_async.c", "net.c", "stream.c", "subtle.c", "tls.c", "worker.c", "window_api.c", "zlib.c", "stream_wrap.c", "quic.c"];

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

/// Whether a helper belongs to a surface that holds no program code of its
/// own.
///
/// Such a surface fires no listener, drains no timer or microtask, and keeps
/// no callback for a stream, a socket or a database. A helper of one of these runs
/// program code only through a closure or an object it is handed, which is
/// what lets `effects` read its arguments as the whole of what it may do. A
/// `process.emit` handed nothing but a string runs every listener, and the
/// surfaces left out are the ones with helpers of that shape.
pub fn holds_no_program_code(name: &str) -> bool {
    static IDX: std::sync::OnceLock<rustc_hash::FxHashSet<&'static str>> = std::sync::OnceLock::new();
    IDX.get_or_init(|| {
        [
            self::array::MEMBERS,
            self::arraybuffer::MEMBERS,
            // Raw bytes and the waits and stores over them: nothing in either
            // calls a closure or fires a listener, `Atomics.wait` blocking the
            // thread rather than running anything.
            self::atomics::MEMBERS,
            self::bytes::MEMBERS,
            self::bigint::MEMBERS,
            self::buffer::MEMBERS,
            self::collection::MEMBERS,
            self::core::MEMBERS,
            self::date::MEMBERS,
            self::intl::MEMBERS,
            self::json::MEMBERS,
            self::math::MEMBERS,
            self::order::MEMBERS,
            self::path::MEMBERS,
            self::querystring::MEMBERS,
            self::regex::MEMBERS,
            self::string::MEMBERS,
            self::symbol::MEMBERS,
            self::text::MEMBERS,
            self::url::MEMBERS,
        ]
        .iter()
        .flat_map(|t| t.iter())
        .filter(|r| !r.flags.has(Flag::LOOP))
        .map(|r| r.name)
        .collect()
    })
    .contains(name)
}

pub fn find(name: &str) -> Option<&'static Rt> {
    static IDX: std::sync::OnceLock<rustc_hash::FxHashMap<&'static str, &'static Rt>> =
        std::sync::OnceLock::new();
    IDX.get_or_init(|| all().map(|r| (r.name, r)).collect()).get(name).copied()
}

/// Which modular runtime archive defines `name` (`ts_*` helper or `ts_elem_*`
/// global). Unknown symbols default to `Component::Core`.
pub fn component_of(name: &str) -> crate::runtime::units::Component {
    use crate::runtime::units::Component;
    static MAP: std::sync::OnceLock<rustc_hash::FxHashMap<&'static str, Component>> =
        std::sync::OnceLock::new();
    let map = MAP.get_or_init(|| {
        let mut m = rustc_hash::FxHashMap::default();
        let groups: &[(Component, &[&[Rt]])] = &[
            (
                Component::Net,
                &[
                    self::dgram::MEMBERS,
                    self::dns::MEMBERS,
                    self::dom::MEMBERS,
                    self::formdata::MEMBERS,
                    self::http::MEMBERS,
                    self::http2::MEMBERS,
                    self::http_parser::MEMBERS,
                    self::httpc::MEMBERS,
                    self::net::MEMBERS,
                    self::pg::MEMBERS,
                    self::quic::MEMBERS,
                    self::sse::MEMBERS,
                    self::url::MEMBERS,
                    self::ws::MEMBERS,
                    self::zlib::MEMBERS,
                ],
            ),
            (
                Component::Tls,
                &[self::crypto::MEMBERS, self::subtle::MEMBERS, self::tls::MEMBERS],
            ),
            (Component::Sqlite, &[self::sqlite::MEMBERS]),
            (Component::Icu, &[self::intl::MEMBERS]),
            (Component::Wasm, &[self::wasi::MEMBERS, self::wasm::MEMBERS]),
            (
                Component::Gfx,
                &[
                    self::canvas::MEMBERS,
                    self::webgpu::MEMBERS,
                    self::window::MEMBERS,
                    self::raylib::audio::MEMBERS,
                    self::raylib::core::MEMBERS,
                    self::raylib::gl::MEMBERS,
                    self::raylib::gui::MEMBERS,
                    self::raylib::models::MEMBERS,
                    self::raylib::shapes::MEMBERS,
                    self::raylib::text::MEMBERS,
                    self::raylib::textures::MEMBERS,
                ],
            ),
            (Component::Media, &[self::audio::MEMBERS, self::webcodecs::MEMBERS]),
        ];
        for &(comp, tables) in groups {
            for &table in tables {
                for r in table {
                    m.insert(r.name, comp);
                }
            }
        }
        // Exact per-symbol overrides where a helper's `rt/*.rs` table differs
        // from the C translation unit that defines it.
        for g in [
            "ts_set_null",
            "ts_net_is_ip",
            "ts_net_is_ipv4",
            "ts_net_is_ipv6",
            "ts_net_canonical",
        ] {
            m.insert(g, Component::Core);
        }
        for g in [
            "ts_glob",
            "ts_glob_iter",
            "ts_glob_all",
            "ts_path_matches_glob",
            "ts_ins_response",
            "ts_ins_headers",
            "ts_ins_params",
        ] {
            m.insert(g, Component::Net);
        }
        for g in ["ts_str_normalize", "ts_str_canonical"] {
            m.insert(g, Component::Icu);
        }
        // `TsElemOps` globals defined outside `core`.
        for g in [
            "ts_elem_http_parser",
            "ts_elem_zlib",
            "ts_elem_ws",
            "ts_elem_wssrv",
            "ts_elem_eventsource",
            "ts_elem_http",
            "ts_elem_js",
            "ts_elem_pg",
            "ts_elem_pg_pool",
            "ts_elem_pg_stmt",
            "ts_elem_headers",
            "ts_elem_msg",
            "ts_elem_quic_session",
            "ts_elem_quic_endpoint",
            "ts_elem_udp",
            "ts_elem_http2_session",
            "ts_elem_watch",
            "ts_elem_formdata",
            "ts_elem_sse",
            "ts_elem_url",
            "ts_elem_params",
        ] {
            m.insert(g, Component::Net);
        }
        for g in [
            "ts_elem_hash",
            "ts_elem_cipher",
            "ts_elem_cryptokey",
            "ts_elem_tlsctx",
        ] {
            m.insert(g, Component::Tls);
        }
        for g in [
            "ts_elem_sqlite_db",
            "ts_elem_sqlite_stmt",
            "ts_elem_sqlite_session",
        ] {
            m.insert(g, Component::Sqlite);
        }
        for g in ["ts_elem_wasm_exn", "ts_elem_wasi"] {
            m.insert(g, Component::Wasm);
        }
        for g in [
            "ts_elem_number_format",
            "ts_elem_plural_rules",
            "ts_elem_list_format",
            "ts_elem_collator",
            "ts_elem_relative_format",
            "ts_elem_display_names",
            "ts_elem_date_time_format",
            "ts_elem_segmenter",
            "ts_elem_segments",
            "ts_elem_duration_format",
            "ts_elem_locale",
        ] {
            m.insert(g, Component::Icu);
        }
        for g in ["ts_elem_gpu", "ts_elem_skia"] {
            m.insert(g, Component::Gfx);
        }
        for g in ["ts_elem_media", "ts_elem_audio"] {
            m.insert(g, Component::Media);
        }
        m
    });
    if let Some(&c) = map.get(name) {
        return c;
    }
    if name.starts_with("ts_wasi_") || name.starts_with("ts_wasm_") || name.starts_with("tsi_wasi_") {
        return Component::Wasm;
    }
    if name.starts_with("ts_intl_") || name.starts_with("tsi_intl_") {
        return Component::Icu;
    }
    if name.starts_with("ts_sqlite_") {
        return Component::Sqlite;
    }
    if name.starts_with("ts_canvas_")
        || name.starts_with("ts_webgpu_")
        || name.starts_with("ts_gfx_")
        || name.starts_with("ts_window_")
        || name.starts_with("ts_rl_")
        || name.starts_with("ts_gui_")
    {
        return Component::Gfx;
    }
    if name.starts_with("ts_audio_")
        || name.starts_with("ts_media_")
        || name.starts_with("ts_video_")
        || name.starts_with("ts_image_")
        || name.starts_with("ts_codec_")
    {
        return Component::Media;
    }
    if name.starts_with("ts_tls") || name.starts_with("ts_crypto_") || name.starts_with("ts_subtle_") {
        return Component::Tls;
    }
    if name.starts_with("ts_http")
        || name.starts_with("ts_url_")
        || name.starts_with("ts_net_")
        || name.starts_with("ts_dns_")
        || name.starts_with("ts_dgram_")
        || name.starts_with("ts_ws_")
        || name.starts_with("ts_sse_")
        || name.starts_with("ts_zlib_")
        || name.starts_with("ts_pg_")
        || name.starts_with("ts_quic_")
        || name.starts_with("ts_dom_")
    {
        return Component::Net;
    }
    Component::Core
}

/// Computes the exact ordered set of modular runtime components a program's
/// LLVM IR (or direct-IR `used_rt` list) needs at link time.
pub fn needed_components(
    ir: &str,
    used_rt: &[&str],
    canvas: bool,
) -> Vec<crate::runtime::units::Component> {
    use crate::runtime::units::Component;
    let mut found = Vec::new();
    let mut push = |c: Component| {
        if c != Component::Core && !found.contains(&c) {
            found.push(c);
        }
    };
    for &name in used_rt {
        push(component_of(name));
    }
    // Scan `@ts_` / `@tsi_` symbol references in textual IR (`declare ... @ts_...`
    // and `@ts_elem_... = external constant %TsElemOps`).
    let bytes = ir.as_bytes();
    let mut i = 0;
    while i + 4 < bytes.len() {
        if bytes[i] == b'@' && bytes[i + 1] == b't' && bytes[i + 2] == b's'
            && (bytes[i + 3] == b'_' || (bytes[i + 3] == b'i' && i + 5 < bytes.len() && bytes[i + 4] == b'_'))
        {
            let start = i + 1;
            let mut end = start + 3;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_')
            {
                end += 1;
            }
            if let Ok(sym) = std::str::from_utf8(&bytes[start..end]) {
                push(component_of(sym));
            }
            i = end;
        } else {
            i += 1;
        }
    }
    Component::expand_deps(&found, canvas)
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
        if r.flags.has(Flag::PURE) {
            attrs.push_str(" memory(none) willreturn");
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
