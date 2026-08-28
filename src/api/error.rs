//! `Error` and its statics.
//!
//! The class itself is declared by the program and laid out by the compiler,
//! which is why only the statics are here.

use super::*;

members! {
    "Error" {
        fn isError(Str) -> Bool = Lower::Todo;
        fn captureStackTrace(Str) -> Void = Lower::Todo;
    }
}
