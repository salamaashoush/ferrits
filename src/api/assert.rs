//! `node:assert`.

use super::*;

members! {
    "assert" {
        opt1 ok(Bool, Str) -> Void = Lower::Todo;
        opt2 equal(Str, Str, Str) -> Void = Lower::Todo;
        opt2 deepEqual(Str, Str, Str) -> Void = Lower::Todo;
    }
}
