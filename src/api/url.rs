//! `node:url`, and the WHATWG `URL` the platform also exposes.
//!
//! `ada` is the implementation node uses and the one to vendor: it parses a
//! URL in 188 nanoseconds against curl's 1471, and it has a C wrapper.

use super::*;

members! {
    "url" {
        fn fileURLToPath(Str) -> Str = Lower::Todo;
        fn pathToFileURL(Str) -> Str = Lower::Todo;
    }

    "URL.prototype" {
        fn toString() -> Str = Lower::Todo;
    }
}
