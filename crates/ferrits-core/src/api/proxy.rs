//! `Proxy`, which needs the dynamic tier.
//!
//! Every trap reaches a property by a name known only at run time, so this
//! waits on the dynamic tier rather than being a surface to fill in. `any` is
//! the entry to that tier and `ROADMAP.md` lists it under "Not implemented".

use super::*;

members! {
    "Proxy" {
        fn revocable(Str, Str) -> Str = Lower::Todo;
    }
}
