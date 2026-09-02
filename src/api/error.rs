//! `Error` and its statics.
//!
//! The class itself is declared by the program and laid out by the compiler,
//! which is why only the statics are here.

use super::*;

members! {
    "Error" {
        // Every type there is, which is why the parameter is `_`: a program
        // asks this of a value it has not narrowed, and `Str` would have made
        // the question unaskable of anything else.
        fn isError(_) -> Bool = Lower::Custom(crate::build::lower::error::is_error);
        fn captureStackTrace(Str) -> Void = Lower::Todo;
    }
}
