//! Signatures for the built-in methods. `infer.rs` uses this to type a call and
//! `lower.rs` uses the same names to pick an implementation, so the two cannot
//! drift apart.

use crate::ty::{FnTy, Ty};

pub struct Sig {
    pub params: Vec<Ty>,
    pub ret: Ty,
    /// Arguments that must be present; the rest are optional.
    pub min: usize,
}

fn sig(params: Vec<Ty>, ret: Ty) -> Option<Sig> {
    let n = params.len();
    Some(Sig { params, ret, min: n })
}

fn sig_opt(params: Vec<Ty>, ret: Ty, min: usize) -> Option<Sig> {
    Some(Sig { params, ret, min })
}

fn fnty(params: Vec<Ty>, ret: Ty) -> Ty {
    Ty::Fn(Box::new(FnTy { params, ret }))
}

pub fn string_method(name: &str) -> Option<Sig> {
    use Ty::*;
    match name {
        "charAt" => sig(vec![Num], Str),
        "charCodeAt" => sig(vec![Num], Num),
        "codePointAt" => sig(vec![Num], Num),
        "at" => sig(vec![Num], Str),
        "indexOf" => sig_opt(vec![Str, Num], Num, 1),
        "lastIndexOf" => sig(vec![Str], Num),
        "includes" => sig(vec![Str], Bool),
        "startsWith" => sig(vec![Str], Bool),
        "endsWith" => sig(vec![Str], Bool),
        "slice" => sig_opt(vec![Num, Num], Str, 1),
        "substring" => sig_opt(vec![Num, Num], Str, 1),
        "toUpperCase" => sig(vec![], Str),
        "toLowerCase" => sig(vec![], Str),
        "trim" | "trimStart" | "trimEnd" => sig(vec![], Str),
        "split" => sig(vec![Str], Array(Box::new(Str))),
        "repeat" => sig(vec![Num], Str),
        "padStart" | "padEnd" => sig_opt(vec![Num, Str], Str, 1),
        "replace" | "replaceAll" => sig(vec![Str, Str], Str),
        "concat" => sig(vec![Str], Str),
        "localeCompare" => sig(vec![Str], Num),
        _ => None,
    }
}

pub fn number_method(name: &str) -> Option<Sig> {
    use Ty::*;
    match name {
        "toFixed" => sig_opt(vec![Num], Str, 0),
        "toString" => sig_opt(vec![Num], Str, 0),
        _ => None,
    }
}

/// Array methods whose result does not depend on a callback's return type.
/// `map`, `reduce`, `find` and friends are handled in `infer.rs` because they
/// need the callback typed first.
pub fn array_method(elem: &Ty, name: &str) -> Option<Sig> {
    use Ty::*;
    let e = elem.clone();
    match name {
        "push" => sig(vec![e], Num),
        // The TypeScript lib types these as `T | undefined`, and they are.
        "pop" | "shift" => sig(vec![], e.opt()),
        "unshift" => sig(vec![e], Num),
        "indexOf" => sig(vec![e], Num),
        "lastIndexOf" => sig(vec![e], Num),
        "includes" => sig(vec![e], Bool),
        "join" => sig_opt(vec![Str], Str, 0),
        "slice" => sig_opt(vec![Num, Num], Array(Box::new(e)), 0),
        "concat" => sig(vec![Array(Box::new(e.clone()))], Array(Box::new(e))),
        "reverse" => sig(vec![], Array(Box::new(e))),
        "fill" => sig(vec![e.clone()], Array(Box::new(e))),
        "forEach" => sig(vec![fnty(vec![e, Num], Void)], Void),
        "filter" => sig(vec![fnty(vec![e.clone(), Num], Bool)], Array(Box::new(e))),
        "findIndex" => sig(vec![fnty(vec![e, Num], Bool)], Num),
        "some" | "every" => sig(vec![fnty(vec![e, Num], Bool)], Bool),
        "sort" => sig_opt(
            vec![fnty(vec![e.clone(), e.clone()], Num)],
            Array(Box::new(e)),
            0,
        ),
        _ => None,
    }
}

pub fn map_method(k: &Ty, v: &Ty, name: &str) -> Option<Sig> {
    use Ty::*;
    match name {
        "get" => sig(vec![k.clone()], v.clone().opt()),
        "set" => sig(vec![k.clone(), v.clone()], Map(Box::new(k.clone()), Box::new(v.clone()))),
        "has" => sig(vec![k.clone()], Bool),
        "delete" => sig(vec![k.clone()], Bool),
        "clear" => sig(vec![], Void),
        "keys" => sig(vec![], Iter(Box::new(k.clone()))),
        "values" => sig(vec![], Iter(Box::new(v.clone()))),
        "entries" => sig(vec![], Iter(Box::new(Tuple(vec![k.clone(), v.clone()])))),
        _ => None,
    }
}

pub fn set_method(t: &Ty, name: &str) -> Option<Sig> {
    use Ty::*;
    match name {
        "add" => sig(vec![t.clone()], Set(Box::new(t.clone()))),
        "has" => sig(vec![t.clone()], Bool),
        "delete" => sig(vec![t.clone()], Bool),
        "clear" => sig(vec![], Void),
        "values" | "keys" => sig(vec![], Iter(Box::new(t.clone()))),
        "entries" => sig(vec![], Iter(Box::new(Tuple(vec![t.clone(), t.clone()])))),
        _ => None,
    }
}

/// Free functions in the global scope.
pub fn global_fn(name: &str) -> Option<Sig> {
    use Ty::*;
    match name {
        "parseInt" => sig_opt(vec![Str, Num], Num, 1),
        "parseFloat" => sig(vec![Str], Num),
        "isNaN" => sig(vec![Num], Bool),
        "isFinite" => sig(vec![Num], Bool),
        "String" => sig(vec![Num], Str),
        "Number" => sig(vec![Str], Num),
        "setTimeout" => sig(vec![fnty(vec![], Void), Num], Void),
        "queueMicrotask" => sig(vec![fnty(vec![], Void)], Void),
        _ => None,
    }
}

/// How an element is represented when a runtime helper has to work on it
/// generically: 0 double, 1 string, 2 pointer, 3 bool, 4 i64.
pub fn elem_kind(t: &Ty, int_repr: bool) -> i32 {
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

/// Members of the supported `node:` modules. The module name is normalised
/// (`node:fs` and `fs` are the same) before lookup.
pub fn module_member(module: &str, name: &str) -> Option<Sig> {
    use Ty::*;
    match (module, name) {
        // Node returns a Buffer when no encoding is given and there is no
        // Buffer type here, so the encoding is required rather than silently
        // returning something different.
        ("fs", "readFileSync") => sig(vec![Str, Str], Str),
        ("fs", "writeFileSync") | ("fs", "appendFileSync") => sig(vec![Str, Str], Void),
        ("fs", "existsSync") => sig(vec![Str], Bool),
        ("fs", "readdirSync") => sig(vec![Str], Array(Box::new(Str))),
        ("fs", "mkdirSync") => sig(vec![Str], Void),
        ("fs", "unlinkSync") | ("fs", "rmSync") => sig(vec![Str], Void),
        ("path", "join") => sig_opt(vec![Str, Str, Str, Str], Str, 1),
        ("path", "resolve") => sig_opt(vec![Str, Str, Str, Str], Str, 1),
        ("path", "basename") => sig_opt(vec![Str, Str], Str, 1),
        ("path", "dirname") | ("path", "extname") => sig(vec![Str], Str),
        ("os", "platform") => sig(vec![], Str),
        ("process", "exit") => sig_opt(vec![Num], Never, 0),
        ("process", "cwd") => sig(vec![], Str),
        _ => None,
    }
}

/// Non-callable members, i.e. properties.
pub fn module_property(module: &str, name: &str) -> Option<Ty> {
    use Ty::*;
    match (module, name) {
        ("process", "argv") => Some(Array(Box::new(Str))),
        ("process", "env") => Some(Map(Box::new(Str), Box::new(Str))),
        ("process", "platform") => Some(Str),
        _ => None,
    }
}

pub fn normalise_module(spec: &str) -> Option<&'static str> {
    match spec.trim_start_matches("node:") {
        "fs" => Some("fs"),
        "path" => Some("path"),
        "os" => Some("os"),
        "process" => Some("process"),
        _ => None,
    }
}
