//! `Proxy`, which needs the dynamic tier.
//!
//! Every trap reaches a property by a name known only at run time, so this is
//! stage 5 of `NEXT-ES2026.md` rather than a surface to fill in.

use super::*;

members! {
    "Proxy" {
        fn revocable(Str, Str) -> Str = Lower::Todo;
    }
}
