//! `node:child_process`.

use super::*;

members! {
    "child_process" {
        rest spawn() -> Str = Lower::Todo;
        rest exec() -> Str = Lower::Todo;
        rest execSync() -> Str = Lower::Todo;
    }
}
