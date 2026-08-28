//! The `node:` surface, declared once.
//!
//! A built-in used to be spelled out in three unrelated places: its TypeScript
//! signature in one file, its lowering to a runtime call in another, and the
//! runtime's own prototype in a third. Nothing tied them together, so an arity
//! that disagreed produced IR that verified and then miscompiled. That is
//! survivable for six functions and not for the surface a real program needs.
//!
//! Here each member is one line carrying both halves. `infer.rs` reads the
//! signature to type a call and `build.rs` reads the lowering to emit one, so
//! the two cannot disagree. Adding a function means adding a line here and its
//! implementation in the runtime; nothing else has to know.
//!
//! ```text
//! opt1 readFileSync(Str, Str) -> Str     = ts_read_file(0);
//! ```
//!
//! reads as: takes two strings of which the first is required, returns a
//! string, and lowers to `ts_read_file` passing argument 0. The lowering names
//! its arguments by position so a helper can reorder them, drop them, or take
//! a constant the source never wrote, which is what the flag arguments in the
//! runtime are.

#![allow(dead_code)]

use crate::ty::Ty;

/// One argument to the runtime helper.
#[derive(Clone, Copy, Debug)]
pub enum Arg {
    /// The call's n-th argument.
    At(usize),
    /// The n-th argument, or this constant when the caller left it off.
    AtOr(usize, Lit),
    /// A constant the source never wrote, such as an append-or-truncate flag.
    Const(Lit),
    /// How many arguments the caller actually passed.
    Given,
}

#[derive(Clone, Copy, Debug)]
pub enum Lit {
    Int(i64),
    F64(f64),
    Bool(bool),
    /// An interned string literal, given by its text.
    Str(&'static str),
    Undef,
}

#[derive(Clone, Copy, Debug)]
pub enum Lower {
    /// Call this helper with these arguments.
    Rt(&'static str, &'static [Arg]),
    /// Read a runtime value that takes no arguments, such as `process.argv`.
    Value(&'static str),
    /// The builder handles it: the lowering is control flow, not a call.
    Custom,
}

pub struct Member {
    pub module: &'static str,
    pub name: &'static str,
    /// Parameter types, in order.
    pub params: fn() -> Vec<Ty>,
    pub ret: fn() -> Ty,
    /// How many parameters are required; the rest are optional.
    pub min: usize,
    /// True for a property such as `process.argv`, which is read rather than
    /// called.
    pub is_property: bool,
    pub lower: Lower,
}

impl Member {
    pub fn sig(&self) -> crate::builtins::Sig {
        crate::builtins::Sig { params: (self.params)(), ret: (self.ret)(), min: self.min }
    }
}

/// Spells a type in the table without writing `Box::new` five times.
macro_rules! t {
    (Str) => { Ty::Str };
    (Num) => { Ty::Num };
    (Bool) => { Ty::Bool };
    (Void) => { Ty::Void };
    (Never) => { Ty::Never };
    ([$($inner:tt)+]) => { Ty::Array(Box::new(t!($($inner)+))) };
    (Map<$k:tt, $v:tt>) => { Ty::Map(Box::new(t!($k)), Box::new(t!($v))) };
    (Set<$($inner:tt)+>) => { Ty::Set(Box::new(t!($($inner)+))) };
    (Promise<$inner:tt>) => { Ty::Promise(Box::new(t!($inner))) };
    (Opt<$($inner:tt)+>) => { t!($($inner)+).opt() };
    // A type spelled with angle brackets is more than one token, so the table
    // writes it parenthesised to keep it a single tree.
    (($($inner:tt)+)) => { t!($($inner)+) };
}

macro_rules! modules {
    ($(
        $module:literal {
            $(
                $(#[$meta:meta])*
                $kind:ident $name:ident ( $($ptype:tt),* ) -> $ret:tt = $lower:expr ;
            )*
        }
    )*) => {
        pub static MEMBERS: &[Member] = &[
            $($(
                Member {
                    module: $module,
                    name: stringify!($name),
                    params: || vec![$(t!($ptype)),*],
                    ret: || t!($ret),
                    min: min_of(stringify!($kind), &[$(stringify!($ptype)),*]),
                    is_property: is_property(stringify!($kind)),
                    lower: $lower,
                },
            )*)*
        ];

        pub static MODULES: &[&str] = &[$($module),*];
    };
}

/// `fn` takes every parameter, `opt1`/`opt2` make that many required, and
/// `prop` is read rather than called.
const fn is_property(kind: &str) -> bool {
    matches!(kind.as_bytes(), b"prop")
}

const fn min_of(kind: &str, params: &[&str]) -> usize {
    match kind.as_bytes() {
        b"opt0" => 0,
        b"opt1" => 1,
        b"opt2" => 2,
        b"prop" => 0,
        _ => params.len(),
    }
}

use Arg::{At, AtOr, Const};
use Lit::Bool as B;

modules! {
    "fs" {
        // Node hands back a Buffer when no encoding is given, and there is no
        // Buffer type here yet, so the encoding is required rather than
        // silently returning something else.
        fn readFileSync(Str, Str) -> Str = Lower::Rt("ts_read_file", &[At(0)]);
        fn writeFileSync(Str, Str) -> Void =
            Lower::Rt("ts_write_file", &[At(0), At(1), Const(B(false))]);
        fn appendFileSync(Str, Str) -> Void =
            Lower::Rt("ts_write_file", &[At(0), At(1), Const(B(true))]);
        fn existsSync(Str) -> Bool = Lower::Rt("ts_exists", &[At(0)]);
        fn readdirSync(Str) -> [Str] = Lower::Rt("ts_readdir", &[At(0)]);
        fn mkdirSync(Str) -> Void = Lower::Rt("ts_mkdir", &[At(0), Const(B(true))]);
        fn unlinkSync(Str) -> Void = Lower::Rt("ts_unlink", &[At(0)]);
        fn rmSync(Str) -> Void = Lower::Rt("ts_unlink", &[At(0)]);
    }

    // node spells the promise-returning half of fs as its own module, so this
    // is `import { readFile } from "node:fs/promises"` and not a property.
    "fs/promises" {
        // The encoding is required for the same reason it is on readFileSync:
        // node hands back a Buffer without one.
        fn readFile(Str, Str) -> (Promise<Str>) =
            Lower::Rt("ts_read_file_async", &[At(0)]);
    }

    "path" {
        // join takes any number of segments, so the runtime takes the array
        // and the builder packs them.
        opt1 join(Str, Str, Str, Str) -> Str = Lower::Custom;
        opt1 resolve(Str, Str, Str, Str) -> Str = Lower::Custom;
        opt1 basename(Str, Str) -> Str = Lower::Rt("ts_basename", &[At(0)]);
        fn dirname(Str) -> Str = Lower::Rt("ts_dirname", &[At(0)]);
        fn extname(Str) -> Str = Lower::Rt("ts_extname", &[At(0)]);
    }

    "os" {
        fn platform() -> Str = Lower::Rt("ts_platform", &[]);
    }

    "process" {
        opt0 exit(Num) -> Never = Lower::Rt("ts_exit", &[AtOr(0, Lit::F64(0.0))]);
        fn cwd() -> Str = Lower::Rt("ts_cwd", &[]);
        prop argv() -> [Str] = Lower::Value("ts_argv");
        prop env() -> (Map<Str, Str>) = Lower::Value("ts_env");
        prop platform() -> Str = Lower::Value("ts_platform");
    }
}

pub fn find(module: &str, name: &str) -> Option<&'static Member> {
    MEMBERS.iter().find(|m| m.module == module && m.name == name)
}

/// `node:fs` and `fs` name the same module; anything else is not one we have.
pub fn normalise(spec: &str) -> Option<&'static str> {
    let bare = spec.trim_start_matches("node:");
    MODULES.iter().find(|m| **m == bare).copied()
}

/// Every member a module exports, for `import * as fs`.
pub fn members_of(module: &str) -> Vec<&'static Member> {
    MEMBERS.iter().filter(|m| m.module == module).collect()
}
