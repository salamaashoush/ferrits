//! `RegExp`.
//!
//! Nothing is vendored, and that is a measurement rather than a preference.
//! Twenty million matches per pattern on this machine, with the subject
//! changing every iteration so that nothing about the call is loop invariant:
//!
//! ```text
//!                     ^-\d    \s+   \x1b\[[0-9;]*m
//! oniguruma 6.9.10    44.8   56.8
//! pcre2 10.47         25.3   27.0
//! re2 11.0.0          17.2   26.2
//! pcre2 with its JIT   7.4    8.3
//! node 26.8 (V8)       8.7   12.4    11.9  ns/match
//! bun 1.4 (JSC)        2.9    9.7     9.1
//! compiled here        4.3    7.6     8.6
//! ```
//!
//! So the fastest engine that could be vendored, PCRE2 with its JIT, is about
//! where node is, and the other three are two to seven times slower than that.
//! Vendoring one would be taking a dependency in order to lose. What is
//! compiled here is a little ahead of bun over the three together and about
//! two thirds of node's time, and it needs nothing linked in.
//!
//! Two things about that table are worth keeping. The subject varies because
//! the first version of it did not, and both bun and the optimiser hoisted the
//! whole loop: it reported 0.65 ns for bun and 1.3 ns here, and neither engine
//! was matching anything. And the last column is where a compiled pattern
//! wins, because a longer pattern is more of the work and less of the call.
//!
//! That table is short subjects, which is what a command line is made of. A
//! long one was the case it did not cover and the case this was losing: every
//! position was attempted, so a nine-kilobyte subject matched at its end cost
//! 290 ms against node's 6. A pattern whose alternatives all begin on the same
//! literal byte now finds the next candidate instead of testing for it, by
//! `memchr` where there is enough subject left to pay for the call and by an
//! inline walk where there is not. The same search is 1 ms, and the short
//! subjects above did not pay for it: the walk is one load and one compare per
//! position, which is less than the attempt it replaces.
//!
//! What is compiled is the subset `src/regex/mod.rs` names, which is every
//! pattern in clap-ts. The rest of ECMAScript's patterns run on QuickJS-ng's
//! libregexp, vendored under `runtime/vendor/libregexp`: it is an ECMAScript
//! engine rather than a Perl one, so it answers what node answers, and it is
//! what a pattern built at run time outside the subset goes through too.

use super::*;

/// Why deprecated legacy `RegExp` static properties are not built.
const LEGACY_REGEXP_STATICS: &str = "it is a deprecated non-standard legacy RegExp static property \
                                     requiring hidden global mutable state on every match; read \
                                     captures off the `exec`/`match` result instead";

/// Helper for legacy `RegExp` static properties whose JavaScript names (`$&`,
/// `$'`, `$*`, `$+`, `$1`..`$9`, `$_`, ``$` ``) are not Rust identifiers and
/// therefore cannot be spelled directly inside `members!`.
const fn legacy_static(name: &'static str, ret: fn(&Ty) -> Ty) -> Member {
    Member {
        surface: "RegExp",
        name,
        params: |_| Vec::new(),
        ret,
        return_inferred: false,
        min: 0,
        is_variadic: false,
        is_rest: false,
        is_property: true,
        is_setter: false,
        ret_from: None,
        params_from: None,
        tuple_args: &[],
        bag: None,
        lower: Lower::Refused(LEGACY_REGEXP_STATICS),
        value: None,
    }
}

fn ret_str(_: &Ty) -> Ty { Ty::Str }
fn ret_bool(_: &Ty) -> Ty { Ty::Bool }

mod base {
    use super::*;

    members! {
        "RegExp" {
            fn escape(Str) -> Str = Lower::Rt("ts_regexp_escape", &[Arg::At(0)]);
            prop input() -> Str = Lower::Refused(LEGACY_REGEXP_STATICS);
            prop lastMatch() -> Str = Lower::Refused(LEGACY_REGEXP_STATICS);
            prop lastParen() -> Str = Lower::Refused(LEGACY_REGEXP_STATICS);
            prop leftContext() -> Str = Lower::Refused(LEGACY_REGEXP_STATICS);
            prop rightContext() -> Str = Lower::Refused(LEGACY_REGEXP_STATICS);
            prop multiline() -> Bool = Lower::Refused(LEGACY_REGEXP_STATICS);
        }

        // The surface of a pattern built at run time. A pattern written down where
        // it is used never reaches here: `src/infer/regex.rs` answers those against
        // the matcher the emitter wrote for it, which is the whole point of writing
        // one. What is left is the object, and it borrows its subject like any
        // other receiver.
        // What `exec` answers. The groups are the array's own elements; these two
        // are what node hangs off the same object and a plain array cannot carry.
        // Both may be absent, as `tsc` declares them: `match` over a pattern built
        // at run time answers the plain array of every match under `g`, which has
        // neither.
        "RegExpMatchArray.prototype" {
            prop index() -> (Opt<Num>) = Lower::Rt("ts_match_index", &[Arg::Recv]);
            prop input() -> (Opt<Str>) = Lower::Rt("ts_match_input", &[Arg::Recv]);
            // The named groups, or `undefined` where the pattern declared none,
            // which is what node answers rather than an empty object.
            prop groups() -> Groups = Lower::Rt("ts_match_groups", &[Arg::Recv]);
            // ES2022 match indices (`d` flag): array of `[start, end]` pairs (or
            // `undefined` for unmatched optional groups), or `undefined` if `d` is unset.
            prop indices() -> (Opt<[(Opt<[Num]>)]>) = Lower::Rt("ts_match_indices", &[Arg::Recv]);
        }

        "RegExp.prototype" {
            fn test(Str) -> Bool = Lower::Rt("ts_regexp_test", &[Arg::Recv, Arg::At(0)]);
            // The receiver is the object; a pattern written down never reaches
            // here, being answered against its own matcher instead.
            // `null` and not `undefined` where nothing matched, which is what a
            // program tests for. Declared as `MatchResult` alone, the printer took
            // the sentinel for an array and walked it: a `console.log` of a failed
            // `exec` on a pattern that was built rather than written down was a
            // segfault, and `src/infer/regex.rs` already answered the option for
            // the written-down one.
            fn exec(Str) -> (Null<MatchResult>) = Lower::Rt(
                "ts_re_exec",
                &[Arg::At(0), Arg::Const(Lit::Undef), Arg::Recv, Arg::Const(Lit::Int(0)),
                  Arg::Const(Lit::Undef)],
            );
            prop source() -> Str = Lower::Rt("ts_regexp_source", &[Arg::Recv]);
            prop flags() -> Str = Lower::Rt("ts_regexp_flags", &[Arg::Recv]);
            prop global() -> Bool = Lower::Rt("ts_regexp_global", &[Arg::Recv]);
            prop ignoreCase() -> Bool = Lower::Rt("ts_regexp_ignore_case", &[Arg::Recv]);
            prop multiline() -> Bool = Lower::Rt("ts_regexp_multiline", &[Arg::Recv]);
            prop dotAll() -> Bool = Lower::Rt("ts_regexp_dot_all", &[Arg::Recv]);
            // Always false, because `y`, `u` and `d` are refused at construction: a
            // pattern carrying one never becomes an object to ask.
            prop sticky() -> Bool = Lower::Rt("ts_regexp_sticky", &[Arg::Recv]);
            prop unicode() -> Bool = Lower::Rt("ts_regexp_unicode", &[Arg::Recv]);
            prop hasIndices() -> Bool = Lower::Rt("ts_regexp_has_indices", &[Arg::Recv]);
            // Where a `g` pattern carries on from. `test` moves it, which is what
            // lets a program walk every match in one pass over the subject instead
            // of cutting the subject up first.
            prop lastIndex() -> Num = Lower::Rt("ts_regexp_last_index", &[Arg::Recv]);
            set lastIndex(Num) -> Void =
                Lower::Rt("ts_regexp_set_last_index", &[Arg::Recv, Arg::At(0)]);

            // The `v` flag's own accessor, which the nine above do not cover.
            prop unicodeSets() -> Bool = Lower::Rt("ts_regexp_unicode_sets", &[Arg::Recv]);
            // `/ab+c/gi` written back out, which is `source` and `flags` with the
            // slashes between them. The helper was `assert.throws`'s, matching a
            // thrown error against a pattern; it is the member's now and the
            // inspector prints one through it too.
            fn toString() -> Str = Lower::Rt("ts_regexp_to_str", &[Arg::Recv]);

            // Annex B, and the one member here that could not work whatever was
            // built: it replaces the pattern of an existing regexp in place, and a
            // pattern here is a matcher emitted at the call site. There is nothing
            // to replace.
            opt1 compile(Str, Str) -> Self = Lower::Refused(
                "it replaces a regexp's pattern in place, and a pattern here is a matcher this \
                 compiler emitted at the call site rather than something the value carries; \
                 write a second literal where a second pattern is meant"
            );
        }
    }
}

const LEGACY_DOLLAR_STATICS: [Member; 15] = [
    legacy_static("$&", ret_str),
    legacy_static("$'", ret_str),
    legacy_static("$*", ret_bool),
    legacy_static("$+", ret_str),
    legacy_static("$1", ret_str),
    legacy_static("$2", ret_str),
    legacy_static("$3", ret_str),
    legacy_static("$4", ret_str),
    legacy_static("$5", ret_str),
    legacy_static("$6", ret_str),
    legacy_static("$7", ret_str),
    legacy_static("$8", ret_str),
    legacy_static("$9", ret_str),
    legacy_static("$_", ret_str),
    legacy_static("$`", ret_str),
];

const fn concat_members<const A: usize, const B: usize, const N: usize>(
    a: &[Member],
    b: &[Member; B],
) -> [Member; N] {
    let mut out = [const {
        legacy_static("", ret_str)
    }; N];
    let mut i = 0;
    while i < A {
        out[i] = Member { ..a[i] };
        i += 1;
    }
    let mut j = 0;
    while j < B {
        out[A + j] = Member { ..b[j] };
        j += 1;
    }
    out
}

const ALL_MEMBERS: [Member; base::MEMBERS.len() + LEGACY_DOLLAR_STATICS.len()] =
    concat_members::<{ base::MEMBERS.len() }, { LEGACY_DOLLAR_STATICS.len() }, { base::MEMBERS.len() + LEGACY_DOLLAR_STATICS.len() }>(
        base::MEMBERS,
        &LEGACY_DOLLAR_STATICS,
    );

pub static MEMBERS: &[Member] = &ALL_MEMBERS;
pub static SURFACES: &[&str] = base::SURFACES;
