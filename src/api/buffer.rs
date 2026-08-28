//! `node:buffer`. A `Buffer` is a `Uint8Array` subclass, so this waits on
//! typed arrays growing the rest of their surface rather than on anything of
//! its own.

use super::*;

members! {
    "buffer" {
        opt1 alloc(Num, Num) -> Str = Lower::Todo;
    }

    "Buffer" {
        opt1 from(Str, Str) -> Str = Lower::Todo;
        fn concat([Str]) -> Str = Lower::Todo;
        fn isBuffer(Str) -> Bool = Lower::Todo;
    }
}
