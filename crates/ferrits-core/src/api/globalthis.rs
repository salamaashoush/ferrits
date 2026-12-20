//! `globalThis`, which names the global object.
//!
//! Reaching a binding through it is a property read by a name, so it needs the
//! dynamic tier for anything but the members already reachable directly.

use super::*;

/// Every name node keeps on the global object in a module.
///
/// These are what a program reading `globalThis` as a record may ask it for. A
/// name not here is absent there; one here this compiler has no value of stops
/// by name.
pub const NODE_GLOBALS: &[&str] = &[
    "AbortController", "AbortSignal", "AggregateError", "Array", "ArrayBuffer", "AsyncDisposableStack",
    "Atomics", "BigInt", "BigInt64Array", "BigUint64Array", "Blob", "Boolean", "BroadcastChannel", "Buffer",
    "ByteLengthQueuingStrategy", "CloseEvent", "CompressionStream", "CountQueuingStrategy", "Crypto",
    "CryptoKey", "CustomEvent", "DOMException", "DataView", "Date", "DecompressionStream", "DisposableStack",
    "Error", "ErrorEvent", "EvalError", "Event", "EventTarget", "File", "FinalizationRegistry",
    "Float16Array", "Float32Array", "Float64Array", "FormData", "Function", "Headers", "Infinity",
    "Int16Array", "Int32Array", "Int8Array", "Intl", "Iterator", "JSON", "Map", "Math", "MessageChannel",
    "MessageEvent", "MessagePort", "NaN", "Navigator", "Number", "Object", "Performance", "PerformanceEntry",
    "PerformanceMark", "PerformanceMeasure", "PerformanceObserver", "PerformanceObserverEntryList",
    "PerformanceResourceTiming", "Promise", "Proxy", "QuotaExceededError", "RangeError",
    "ReadableByteStreamController", "ReadableStream", "ReadableStreamBYOBReader", "ReadableStreamBYOBRequest",
    "ReadableStreamDefaultController", "ReadableStreamDefaultReader", "ReferenceError", "Reflect", "RegExp",
    "Request", "Response", "Set", "SharedArrayBuffer", "Storage", "String", "SubtleCrypto", "SuppressedError",
    "Symbol", "SyntaxError", "Temporal", "TextDecoder", "TextDecoderStream", "TextEncoder",
    "TextEncoderStream", "TransformStream", "TransformStreamDefaultController", "TypeError", "URIError", "URL",
    "URLPattern", "URLSearchParams", "Uint16Array", "Uint32Array", "Uint8Array", "Uint8ClampedArray",
    "WeakMap", "WeakRef", "WeakSet", "WebAssembly", "WebSocket", "WritableStream",
    "WritableStreamDefaultController", "WritableStreamDefaultWriter", "atob", "btoa", "clearImmediate",
    "clearInterval", "clearTimeout", "console", "crypto", "decodeURI", "decodeURIComponent", "encodeURI",
    "encodeURIComponent", "escape", "eval", "fetch", "global", "globalThis", "isFinite", "isNaN",
    "localStorage", "navigator", "parseFloat", "parseInt", "performance", "process", "queueMicrotask",
    "sessionStorage", "setImmediate", "setInterval", "setTimeout", "structuredClone", "undefined", "unescape",
];

members! {
    "globalThis" {
        fn valueOf() -> Str = Lower::Todo;

        // The timers, reached through the object that names them rather than
        // directly. A module exporting its own `setTimeout` has no other way
        // to write one: the export shadows the global inside the module, which
        // is exactly what `lib/node/timers/promises.ts` does. Each lowers through
        // the global of the same name, so there is one of every one of them.
        opt1 setTimeout((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        opt1 setInterval((Fn() -> Void), Num) -> Timeout =
            Lower::Custom(crate::build::lower::globals::call);
        fn clearTimeout(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn clearInterval(Timeout) -> Void = Lower::Rt("ts_clear_timeout", &[At(0)]);
        fn queueMicrotask((Fn() -> Void)) -> Void =
            Lower::Custom(crate::build::lower::globals::call);
        opt0 Boolean(Unknown) -> Bool value crate::build::lower::globals::boolean_value =
            Lower::Custom(crate::build::lower::globals::call);
        opt0 String(Unknown) -> Str value crate::build::lower::globals::string_value =
            Lower::Custom(crate::build::lower::globals::call);
        opt0 Number(Unknown) -> Num value crate::build::lower::globals::number_value =
            Lower::Custom(crate::build::lower::globals::call);
    }
}
