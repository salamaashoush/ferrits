//! `console`.
//!
//! `log` and its aliases take any number of arguments of any printable type,
//! which is what `rest` says. Their typing stays custom because what console
//! refuses is part of it: an array, a class instance or a `void` has no
//! printed form here yet, and saying so at the call is better than printing
//! something node would not.

use super::*;

members! {
    "console" {
        rest log() -> Void = Lower::Custom;
        rest error() -> Void = Lower::Custom;
        rest warn() -> Void = Lower::Custom;
        rest info() -> Void = Lower::Custom;

        rest debug() -> Void = Lower::Todo;
        rest trace() -> Void = Lower::Todo;
        rest table() -> Void = Lower::Todo;
        rest dir() -> Void = Lower::Todo;
        rest group() -> Void = Lower::Todo;
        rest groupEnd() -> Void = Lower::Todo;
        rest assert() -> Void = Lower::Todo;
        rest count() -> Void = Lower::Todo;
        rest time() -> Void = Lower::Todo;
        rest timeEnd() -> Void = Lower::Todo;
    }
}
