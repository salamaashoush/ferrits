//! The `length` a builtin function reports when a program holds it as a value.
//!
//! The specification sets each one by hand rather than by counting required
//! parameters: `Math.max` takes any number and reports 2, `JSON.stringify`
//! requires one and reports 3, and node's own functions report what their
//! JavaScript declares. These are node's answers, read off the functions
//! themselves; a builtin missing here reports its required count.

pub fn builtin_length(surface: &str, name: &str) -> Option<u32> {
    let n = match (surface, name) {
        ("", "parseInt" | "setTimeout" | "setInterval" | "structuredClone") => 2,
        (
            "",
            "parseFloat" | "isNaN" | "isFinite" | "encodeURIComponent" | "decodeURIComponent" | "encodeURI"
            | "decodeURI" | "setImmediate" | "clearTimeout" | "clearInterval" | "clearImmediate"
            | "queueMicrotask" | "fetch" | "atob" | "btoa" | "Number" | "String" | "Boolean" | "BigInt"
            | "escape" | "unescape",
        ) => 1,
        ("", "Symbol") => 0,
        ("Math", "atan2" | "hypot" | "imul" | "max" | "min" | "pow") => 2,
        ("Math", "random") => 0,
        ("Math", _) => 1,
        ("JSON", "stringify") => 3,
        ("JSON", "parse") => 2,
        ("JSON", "rawJSON" | "isRawJSON") => 1,
        ("Object", "defineProperty") => 3,
        (
            "Object",
            "assign" | "getOwnPropertyDescriptor" | "hasOwn" | "is" | "create" | "defineProperties"
            | "setPrototypeOf" | "groupBy",
        ) => 2,
        ("Object", _) => 1,
        ("Number", "parseInt") => 2,
        ("Number", _) => 1,
        ("String", "fromCharCode" | "fromCodePoint" | "raw") => 1,
        ("Array", "of") => 0,
        ("Array", "isArray" | "from" | "fromAsync") => 1,
        ("Promise", "withResolvers") => 0,
        ("Promise", _) => 1,
        ("console", _) => 0,
        ("Reflect", "defineProperty" | "apply" | "set") => 3,
        ("Reflect", "getPrototypeOf" | "isExtensible" | "ownKeys" | "preventExtensions") => 1,
        ("Reflect", _) => 2,
        ("Date", "now") => 0,
        ("Date", "parse") => 1,
        ("Date", "UTC") => 7,
        ("Symbol", "for" | "keyFor") => 1,
        _ => return None,
    };
    Some(n)
}
